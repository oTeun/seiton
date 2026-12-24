//! What counts as a video file (#393): the name must say so and the content must agree. Pure.

/// How much of a file [`is_video`] looks at.
pub(super) const HEAD: usize = 1024;

/// The containers [`is_video`] knows. All of them are episodes for the library too.
const EXTENSIONS: &[&str] = &[
    "3g2", "3gp", "asf", "avi", "f4v", "flv", "m2ts", "m2v", "m4v", "mkv", "mov", "mp4", "mpe",
    "mpeg", "mpg", "mts", "ogm", "ogv", "rm", "rmvb", "ts", "vob", "webm", "wmv",
];

pub(super) fn is_video_name(name: &str) -> bool {
    // "._Show.mkv" is what macOS stores next to "Show.mkv", not a video.
    !name.starts_with("._")
        && name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)))
}

/// Whether a file that starts with `head` is a video, whatever its name. `head` is the first
/// [`HEAD`] bytes, or the whole file when it is shorter.
pub(super) fn is_video(head: &[u8]) -> bool {
    let has = |text: &[u8]| head.windows(text.len()).any(|w| w == text);
    match head {
        // Matroska and WebM name themselves in the EBML header.
        [0x1a, 0x45, 0xdf, 0xa3, ..] => has(b"matroska") || has(b"webm"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'A',
            b'V',
            b'I',
            b' ',
            ..,
        ] => true,
        [b'F', b'L', b'V', 1, ..] => true,
        [b'.', b'R', b'M', b'F', ..] => true,
        // ASF (WMV).
        [0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, ..] => true,
        // Ogg also holds music.
        [b'O', b'g', b'g', b'S', ..] => has(b"\x80theora") || has(b"\x01video"),
        // MPEG program and video streams.
        [0, 0, 1, 0xba | 0xb3, ..] => true,
        _ => is_mp4(head) || is_transport_stream(head, 0, 188) || is_transport_stream(head, 4, 192),
    }
}

/// MP4, MOV and 3GP: boxes with a size and a type. Old MOV files have no `ftyp` box first.
fn is_mp4(head: &[u8]) -> bool {
    let Some((size, rest)) = head.split_first_chunk::<4>() else {
        return false;
    };
    let size = u32::from_be_bytes(*size);
    match rest {
        // The same boxes also hold music and pictures.
        [b'f', b't', b'y', b'p', brand @ ..] => {
            size >= 16
                && brand.len() >= 4
                && ![
                    "M4A ", "M4B ", "M4P ", "F4A ", "F4B ", "heic", "heix", "mif1", "avif",
                ]
                .iter()
                .any(|b| brand.starts_with(b.as_bytes()))
        }
        // Size 1: the real one follows, for more than 4 GB.
        [b'm', b'o', b'o', b'v', ..] | [b'w', b'i', b'd', b'e', ..] => size >= 8,
        [b'm', b'd', b'a', b't', ..] => size >= 8 || size == 1,
        _ => false,
    }
}

/// MPEG-TS: packets of `stride` bytes with a sync byte at `offset`. M2TS adds a timestamp.
fn is_transport_stream(head: &[u8], offset: usize, stride: usize) -> bool {
    let syncs = head.iter().skip(offset).step_by(stride);
    syncs.len() >= 4 && head.iter().skip(offset).step_by(stride).all(|b| *b == 0x47)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for name in ["Show - 01.mkv", "a.MP4", "Show.v2.webm", "x.m2ts"] {
            assert!(is_video_name(name), "{name}");
        }
        for name in [
            "setup.exe",
            "Show - 01.mkv.exe",
            "Show - 01.mkv ",
            "Show - 01.mkv.",
            "Show\u{202e}vkm.exe",
            "Show - 01.ass",
            "Show.zip",
            "Show.mka",
            "._Show - 01.mkv",
            "mkv",
            "",
        ] {
            assert!(!is_video_name(name), "{name}");
        }
        // The library must see everything that gets downloaded.
        for ext in EXTENSIONS {
            assert!(seiton_matching::is_video_file(&format!("a.{ext}")), "{ext}");
        }
    }

    #[test]
    fn content() {
        let mkv = b"\x1a\x45\xdf\xa3\xa3\x42\x86\x81\x01\x42\x82\x88matroska\x42\x87\x81\x04";
        let ts = |offset: usize, stride: usize| {
            let mut v = vec![0u8; HEAD];
            v.iter_mut()
                .skip(offset)
                .step_by(stride)
                .for_each(|b| *b = 0x47);
            v
        };
        let videos: &[&[u8]] = &[
            mkv,
            b"\x1a\x45\xdf\xa3\x9f\x42\x82\x84webm",
            b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2avc1mp41",
            b"\0\0\0\x14ftypqt  \0\0\0\0qt  ",
            b"\0\0\0\x08wide\0\x01\0\0mdat",
            b"\0\0\0\x01mdat\0\0\0\x02\0\0\0\0",
            b"RIFF\x10\0\0\0AVI LIST",
            b"FLV\x01\x05\0\0\0\x09",
            b".RMF\0\0\0\x12",
            b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\0\xaa\0\x62\xce\x6c",
            b"OggS\0\x02\0\0\0\0\0\0\0\0\x80theora\x03",
            b"\0\0\x01\xba\x44\0",
            &ts(0, 188),
            &ts(4, 192),
        ];
        for v in videos {
            assert!(is_video(v), "{v:?}");
        }
        let others: &[&[u8]] = &[
            b"",
            &[0; HEAD],
            b"MZ\x90\0\x03\0\0\0\x04\0\0\0",
            b"\x7fELF\x02\x01\x01",
            b"PK\x03\x04\x14\0\0\0",
            b"Rar!\x1a\x07\x01\0",
            b"7z\xbc\xaf\x27\x1c",
            b"#!/bin/sh\nexit",
            b"<html><script>",
            b"%PDF-1.7",
            b"\x1a\x45\xdf\xa3\xa3 something else",
            b"RIFF\x10\0\0\0WAVEfmt ",
            b"OggS\0\x02\0\0\0\0\0\0\0\0\x01vorbis",
            b"ID3\x04\0\0",
            b"\0\0\0\x20ftypM4A \0\0\0\0",
            b"\0\0\0\x18ftypavif\0\0\0\0",
            b"\0\0\0\x20ftyp",
            b"G",
            b"GIF89a",
        ];
        for v in others {
            assert!(!is_video(v), "{v:?}");
        }
    }
}
