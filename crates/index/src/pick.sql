-- Which release each album is, until its files say so.
CREATE TABLE pick (
    -- What identifies the album, with empty text for whatever it doesn't have.
    -- The folder is relative to the library's folder.
    folder    BLOB NOT NULL,
    title     TEXT NOT NULL,
    artist    TEXT NOT NULL,
    own_id    TEXT NOT NULL,
    -- Whether someone chose it, and not we.
    is_chosen INTEGER NOT NULL,
    -- The release and how it fits, as JSON.
    details   TEXT NOT NULL,
    PRIMARY KEY (folder, title, artist, own_id)
) STRICT, WITHOUT ROWID;
