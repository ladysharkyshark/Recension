-- Every file in the library, not only music.
CREATE TABLE file (
    id       INTEGER PRIMARY KEY,
    -- Relative to the library's folder. Not always valid text, so it's bytes.
    path     BLOB NOT NULL UNIQUE,
    -- These three tell whether the file changed. Times are in nanoseconds.
    size     INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    changed  INTEGER NOT NULL,
    -- Version of the code that read the file. See READER.
    reader   INTEGER NOT NULL,
    -- Why an audio file couldn't be read.
    error    TEXT
) STRICT;

-- What a readable audio file says about its sound.
CREATE TABLE audio (
    file        INTEGER PRIMARY KEY REFERENCES file ON DELETE CASCADE,
    codec       TEXT NOT NULL,
    sample_rate INTEGER NOT NULL,
    bit_depth   INTEGER,
    channels    INTEGER NOT NULL,
    duration    INTEGER NOT NULL,
    md5         BLOB,
    has_picture INTEGER NOT NULL,
    has_id3     INTEGER NOT NULL
) STRICT;

-- Tags, exactly as they are in the file.
CREATE TABLE tag (
    file     INTEGER NOT NULL REFERENCES file ON DELETE CASCADE,
    position INTEGER NOT NULL,
    -- Missing if the tag is malformed. Then the value is all of its bytes.
    name     TEXT,
    value    BLOB NOT NULL,
    PRIMARY KEY (file, position)
) STRICT, WITHOUT ROWID;
