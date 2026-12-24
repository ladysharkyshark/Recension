-- What we put into the lossy copy.
CREATE TABLE made (
    -- Relative to the copy's folder.
    output     BLOB NOT NULL,
    -- Whether we were about to put it there, and may not have finished.
    is_pending INTEGER NOT NULL,
    -- Where it comes from, relative to the library's folder.
    source     BLOB NOT NULL,
    method     TEXT NOT NULL,
    version    BLOB NOT NULL,
    identity   BLOB NOT NULL,
    -- The file in the copy, like in the table for the library.
    size       INTEGER NOT NULL,
    modified   INTEGER NOT NULL,
    changed    INTEGER NOT NULL,
    PRIMARY KEY (output, is_pending)
) STRICT, WITHOUT ROWID;
