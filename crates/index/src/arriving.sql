-- Albums that are ready to be moved into the library. Once one is in here, an
-- interrupted import can be finished.
CREATE TABLE arriving (
    album    INTEGER NOT NULL,
    -- For a new file, this is its name in the folder with prepared files.
    position INTEGER NOT NULL,
    -- Whether it's a new file, an old one that it replaces, or an original that
    -- goes to the trash in the end.
    role     TEXT NOT NULL,
    -- Where it is or will be. Relative to the library's folder, except for originals.
    path     BLOB NOT NULL,
    -- For a new file, this is about the prepared one.
    size     INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    changed  INTEGER NOT NULL,
    PRIMARY KEY (album, position)
) STRICT, WITHOUT ROWID;
