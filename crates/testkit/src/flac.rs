//! Builds FLAC files, including damaged ones.
//!
//! They have real metadata but no real sound, which is enough for anything that
//! only reads metadata.

/// What goes into a FLAC file. Change the fields, then call
/// [`build`](Self::build).
#[derive(Clone, Debug)]
pub struct Flac {
    /// Samples per second.
    pub sample_rate: u32,
    /// Bits per sample.
    pub bit_depth: u8,
    /// Number of channels.
    pub channels: u8,
    /// Samples per channel. 0 means unknown.
    pub samples: u64,
    /// Checksum of the decoded sound.
    pub md5: [u8; 16],
    /// Written before the file proper. Meant for ID3 tags.
    pub prefix: Vec<u8>,
    /// The metadata blocks after the first one, as type and content.
    pub blocks: Vec<(u8, Vec<u8>)>,
    /// Stands in for the sound.
    pub audio: Vec<u8>,
}

impl Default for Flac {
    /// One second of 16-bit stereo at 44.1 kHz, without tags.
    fn default() -> Self {
        Self {
            sample_rate: 44_100,
            bit_depth: 16,
            channels: 2,
            samples: 44_100,
            md5: *b"checksum of song",
            prefix: Vec::new(),
            blocks: Vec::new(),
            audio: vec![0xff, 0xf8],
        }
    }
}

impl Flac {
    /// Adds a block with these comments, such as `b"TITLE=Hunter"`.
    #[must_use]
    pub fn comments<C: AsRef<[u8]>>(self, comments: impl IntoIterator<Item = C>) -> Self {
        self.block(4, comment_block(comments))
    }

    /// Adds a picture that takes up this many bytes.
    #[must_use]
    pub fn picture(self, size: u32) -> Self {
        self.image(3, &vec![0; size as usize])
    }

    /// Adds the content of an image file. Kind 3 is the front cover.
    #[must_use]
    pub fn image(self, kind: u32, image: &[u8]) -> Self {
        let size = u32::try_from(image.len()).expect("a small image");
        let mut block = Vec::new();
        block.extend(kind.to_be_bytes());
        block.extend(9_u32.to_be_bytes());
        block.extend(b"image/png");
        block.extend([0; 20]); // no description, size or colours
        block.extend(size.to_be_bytes());
        block.extend(image);
        self.block(6, block)
    }

    /// Adds any block.
    #[must_use]
    pub fn block(mut self, kind: u8, content: Vec<u8>) -> Self {
        self.blocks.push((kind, content));
        self
    }

    /// Puts an ID3 tag with this title in front.
    #[must_use]
    pub fn id3(mut self, title: &str) -> Self {
        let size = |bytes: usize| u8::try_from(bytes).expect("a short title");
        self.prefix.extend(b"ID3\x04\0\0\0\0\0");
        self.prefix.push(size(title.len() + 11));
        self.prefix.extend(b"TIT2\0\0\0");
        self.prefix.push(size(title.len() + 1));
        self.prefix.extend(b"\0\0\x03");
        self.prefix.extend(title.as_bytes());
        self
    }

    /// The finished file.
    #[must_use]
    pub fn build(&self) -> Vec<u8> {
        let mut info = vec![0x10, 0, 0x10, 0, 0, 0, 0, 0, 0, 0];
        let packed = u64::from(self.sample_rate) << 44
            | u64::from(self.channels - 1) << 41
            | u64::from(self.bit_depth - 1) << 36
            | self.samples;
        info.extend(packed.to_be_bytes());
        info.extend(self.md5);

        let mut file = self.prefix.clone();
        file.extend(b"fLaC");
        let blocks = [(0, info)].into_iter().chain(self.blocks.clone());
        for (index, (kind, content)) in blocks.enumerate() {
            let last = index == self.blocks.len();
            let size = u32::try_from(content.len()).expect("a small block");
            file.push(kind | u8::from(last) << 7);
            file.extend(&size.to_be_bytes()[1..]);
            file.extend(content);
        }
        file.extend(&self.audio);
        file
    }
}

/// The content of a block with comments.
#[must_use]
pub fn comment_block<C: AsRef<[u8]>>(comments: impl IntoIterator<Item = C>) -> Vec<u8> {
    let sized = |bytes: &[u8]| {
        let size = u32::try_from(bytes.len()).expect("a small comment");
        [&size.to_le_bytes(), bytes].concat()
    };
    let comments: Vec<_> = comments.into_iter().map(|c| sized(c.as_ref())).collect();
    let count = u32::try_from(comments.len()).expect("few comments");
    [
        sized(b"testkit"),
        count.to_le_bytes().into(),
        comments.concat(),
    ]
    .concat()
}
