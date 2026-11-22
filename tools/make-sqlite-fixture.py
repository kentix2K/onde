# Régénère crates/import/tests/fixtures/sample.db avec le vrai SQLite (module Python sqlite3).
# Usage : python tools/make-sqlite-fixture.py
import os
import sqlite3

p = os.path.join(os.path.dirname(__file__), "..", "crates", "import", "tests", "fixtures", "sample.db")
if os.path.exists(p):
    os.remove(p)
c = sqlite3.connect(p)
c.execute("PRAGMA page_size=512")
c.execute('CREATE TABLE "items" ("id" INTEGER PRIMARY KEY, "name" TEXT NOT NULL, big INTEGER, ratio REAL, data BLOB)')
for i in range(1, 601):
    name = f"nom {i} é✓" if i % 50 else ("long " * (300 + i))
    big = None if i % 7 == 0 else (i * 1000003) * (-1 if i % 2 else 1) * (10**9 if i % 3 == 0 else 1)
    c.execute("insert into items values (?,?,?,?,?)", (i, name, big, i / 3, bytes([i % 256]) * (i % 5)))
c.execute("ALTER TABLE items ADD COLUMN extra TEXT")
c.execute("update items set extra='x' where id=600")
c.execute("CREATE TABLE other (k TEXT PRIMARY KEY, v INTEGER)")
c.execute("insert into other values ('a', 1)")
c.commit()
c.execute("VACUUM")
c.close()
print(os.path.getsize(p))
