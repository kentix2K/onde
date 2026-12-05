#!/usr/bin/env python3
"""Outil de développement : récupère les paroles synchronisées (.lrc) sur LRCLIB.

L'appli onde, elle, ne va jamais sur Internet : elle lit seulement les fichiers rangés ici.

    onde-cli lib export --db %APPDATA%\\onde\\library.bin > tracks.tsv
    python tools/fetch-lyrics.py tracks.tsv [--out DOSSIER] [--limit N] [--retry]

- Seules les paroles **déjà calées dans le temps** sont gardées (champ `syncedLyrics`).
- Un fichier par morceau : `<clé>.lrc`, clé = FNV-1a 64 bits du chemin (comme la synchro).
- `_etat.tsv` retient ce qui a déjà été demandé : relancer l'outil ne redemande que les
  nouveaux morceaux (`--retry` : redemander aussi ceux qui n'avaient pas été trouvés).
- Ce qui est envoyé à LRCLIB : titre, artiste, durée. Rien d'autre.
- Requêtes une par une, avec une pause (règles d'usage de LRCLIB), `Retry-After` respecté.
"""

import argparse
import json
import os
import random
import re
import sys
import time
import unicodedata
import urllib.error
import urllib.parse
import urllib.request

BASE = "https://lrclib.net/api"
USER_AGENT = "onde-lyrics-tool 0.1 (lecteur de musique hors ligne, usage personnel)"
PAUSE = 0.75  # s entre deux requêtes (~80/min, sous la limite d'un client identifié)
MAX_LRC = 300_000  # octets : au-delà, ce n'est pas un fichier de paroles
STAMP = re.compile(r"^\[\d{1,3}:\d{2}([.:]\d{1,3})?\]", re.M)


def key_for_path(path: str) -> str:
    h = 0xCBF29CE484222325
    for b in path.encode("utf-8"):
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return f"{h:016x}"


def norm(s: str) -> str:
    """Minuscules, sans accents ni ponctuation, pour comparer deux titres."""
    s = unicodedata.normalize("NFKD", s.lower())
    s = "".join(c for c in s if not unicodedata.combining(c))
    return re.sub(r"[^a-z0-9]+", " ", s).strip()


def clean_title(t: str) -> str:
    """Enlève « (Official Video) », « [Clip officiel] », « feat. X »..."""
    t = re.sub(r"[\(\[][^\)\]]*[\)\]]", " ", t)
    t = re.sub(r"\b(feat|ft)\.?\s.*$", " ", t, flags=re.I)
    return re.sub(r"\s+", " ", t).strip(" -–|")


def first_artist(a: str) -> str:
    return re.split(r",|&| x | feat\.? | ft\.? ", a, maxsplit=1, flags=re.I)[0].strip()


last_request = 0.0


def http_json(path: str, params: dict):
    """Renvoie (statut, json ou None). Attend entre les requêtes et sur 429 / 503."""
    global last_request
    url = f"{BASE}{path}?{urllib.parse.urlencode(params)}"
    for attempt in range(5):
        wait = PAUSE - (time.monotonic() - last_request)
        if wait > 0:
            time.sleep(wait)
        last_request = time.monotonic()
        req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
        try:
            with urllib.request.urlopen(req, timeout=30) as r:
                if "json" not in r.headers.get("Content-Type", ""):
                    return r.status, None
                return r.status, json.loads(r.read(8_000_000).decode("utf-8", "replace"))
        except urllib.error.HTTPError as e:
            if e.code in (429, 503):
                try:
                    delay = float(e.headers.get("Retry-After", "5"))
                except ValueError:
                    delay = 5.0
                time.sleep(max(delay, 1.0) * (1.0 + 0.3 * random.random()))
                continue
            return e.code, None
        except (urllib.error.URLError, TimeoutError, OSError, ValueError):
            time.sleep(3.0 * (attempt + 1))
    return 0, None


def usable(rec) -> bool:
    s = rec.get("syncedLyrics") if isinstance(rec, dict) else None
    return isinstance(s, str) and len(s.encode("utf-8")) <= MAX_LRC and len(STAMP.findall(s)) >= 3


def lookup(title: str, artist: str, secs: float):
    """Renvoie (paroles .lrc ou None, méthode, erreur réseau ?)."""
    # 1. Signature exacte.
    params = {"track_name": title, "artist_name": artist, "duration": round(secs)}
    status, rec = http_json("/get", params)
    if status == 200 and usable(rec):
        return rec["syncedLyrics"], "exact", False
    # Fiche marquée « instrumental » : on tente quand même la recherche (la marque est
    # parfois posée à tort sur une fiche alors qu'une autre a les paroles).
    instrumental = status == 200 and isinstance(rec, dict) and bool(rec.get("instrumental"))
    if status not in (200, 404):
        return None, f"erreur {status}", True
    # 2. Recherche avec un titre nettoyé, en gardant un enregistrement de même durée (±2 s)
    #    et de même titre : c'est la durée qui garantit que les temps collent à ce fichier.
    ct, fa = clean_title(title) or title, first_artist(artist)
    status, recs = http_json("/search", {"track_name": ct, "artist_name": fa})
    if status != 200 or not isinstance(recs, list):
        return None, f"erreur {status}", status != 404
    want_t, want_a = norm(ct), norm(fa)
    best = None
    for rec in recs:
        if not usable(rec):
            continue
        try:
            diff = abs(float(rec.get("duration") or 0) - secs)
        except (TypeError, ValueError):
            continue
        rt = norm(clean_title(str(rec.get("trackName") or "")))
        ra = norm(str(rec.get("artistName") or ""))
        if diff <= 2.0 and rt == want_t and (want_a in ra or ra in want_a) and ra:
            if best is None or diff < best[0]:
                best = (diff, rec)
    if best:
        return best[1]["syncedLyrics"], "recherche", False
    return None, "instrumental" if instrumental else "absent", False


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("tracks")
    ap.add_argument("--out")
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--retry", action="store_true")
    a = ap.parse_args()

    out = a.out
    if not out:
        base = os.environ.get("ONDE_DATA_DIR") or os.path.join(os.environ["APPDATA"], "onde")
        out = os.path.join(base, "lyrics")
    os.makedirs(out, exist_ok=True)
    state_path = os.path.join(out, "_etat.tsv")
    state = {}
    if os.path.exists(state_path):
        for line in open(state_path, encoding="utf-8"):
            f = line.rstrip("\n").split("\t")
            if len(f) >= 2:
                state[f[0]] = f[1]

    rows = []
    for line in open(a.tracks, encoding="utf-8"):
        f = line.rstrip("\n").split("\t")
        if len(f) == 5 and f[0].isdigit():
            rows.append(f)

    done = found = asked = errors = 0
    with open(state_path, "a", encoding="utf-8", newline="\n") as st:
        for ms, title, artist, _album, path in rows:
            key = key_for_path(path)
            lrc = os.path.join(out, key + ".lrc")
            prev = state.get(key)
            if os.path.exists(lrc) or (prev and not (a.retry and prev == "absent")):
                done += 1
                found += os.path.exists(lrc)
                continue
            secs = int(ms) / 1000.0
            if not title.strip() or not artist.strip() or not 1 <= secs <= 3600:
                st.write(f"{key}\tignore\tsans titre, artiste ou durée\n")
                continue
            if a.limit and asked >= a.limit:
                break
            asked += 1
            text, how, net_error = lookup(title, artist, secs)
            if net_error:
                errors += 1  # pas noté : sera redemandé au prochain lancement
                if errors >= 20:
                    print("Trop d'erreurs réseau : arrêt.", flush=True)
                    break
                continue
            if text:
                tmp = lrc + ".tmp"
                with open(tmp, "w", encoding="utf-8", newline="\n") as f:
                    f.write(text.replace("\r\n", "\n").strip() + "\n")
                os.replace(tmp, lrc)
                found += 1
                st.write(f"{key}\ttrouve\t{how}\n")
            else:
                st.write(f"{key}\tabsent\t{how}\n")
            st.flush()
            if asked % 50 == 0:
                print(f"{asked} demandés, {found} avec paroles au total", flush=True)
    total = len(rows)
    print(f"Terminé : {found} morceaux avec paroles sur {total} ; {asked} demandés cette fois, "
          f"{done} déjà traités, {errors} erreurs réseau.", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
