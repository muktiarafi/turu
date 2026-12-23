//! Turu: reads a map SWF's tags, past the ones that can't be parsed.
//!
//! Some of AQW's maps have a broken tag that Flash and Ruffle skip (`/shadowfortress` has a sound
//! in a format that doesn't exist, `/frostvale` a bad text). `swf::parse_swf` gives up on the
//! whole file there, which would leave the map without cells, pads and items.

use swf::avm2::types::AbcFile;
use swf::extensions::ReadSwfExt;
use swf::read::Reader;
use swf::{SwfBuf, Tag};

/// Maximum map SWF size (compressed or uncompressed header length) we will read.
pub(crate) const MAX_SWF_BYTES: usize = 64 * 1024 * 1024;

/// Rejects oversized SWF inputs before decompression. `swf::decompress_swf` caps its
/// decompression reader at `uncompressed_len - 8` (`Read::take`), so bounding the header's
/// uncompressed length also bounds the decompressed output.
pub(crate) fn check_swf_size(swf_data: &[u8]) -> Result<(), String> {
    if swf_data.len() > MAX_SWF_BYTES {
        return Err(format!("SWF too large ({} bytes)", swf_data.len()));
    }
    if swf_data.len() >= 8 && matches!(&swf_data[..3], b"FWS" | b"CWS" | b"ZWS") {
        let uncompressed = u32::from_le_bytes([swf_data[4], swf_data[5], swf_data[6], swf_data[7]]) as usize;
        if uncompressed > MAX_SWF_BYTES {
            return Err(format!("SWF too large ({uncompressed} bytes uncompressed)"));
        }
    }
    Ok(())
}

/// The SWF's tags in order, without those that can't be parsed. Fails when the file is cut off.
pub fn read_tags(swf: &SwfBuf) -> Result<Vec<Tag<'_>>, String> {
    let version = swf.header.version();
    let mut tags = Vec::new();
    let mut rest = swf.data.as_slice();
    loop {
        let mut reader = Reader::new(rest, version);
        let (_, length) = reader
            .read_tag_code_and_length()
            .map_err(|e| format!("not a whole SWF: {e}"))?;
        let next = reader
            .as_slice()
            .get(length..)
            .ok_or("not a whole SWF: a tag is cut off")?;
        match Reader::new(rest, version).read_tag() {
            Ok(Tag::End) => return Ok(tags),
            Ok(tag) => tags.push(tag),
            Err(e) => tracing::debug!("skipping a map SWF tag: {e}"),
        }
        rest = next;
    }
}

/// Visits each AS3 bytecode file of a map SWF, one at a time, skipping those that can't be parsed.
pub(crate) fn visit_abcs(swf_data: &[u8], mut visit: impl FnMut(AbcFile)) -> Result<(), String> {
    check_swf_size(swf_data)?;
    let buf = swf::decompress_swf(swf_data).map_err(|e| format!("not a SWF: {e}"))?;
    for tag in read_tags(&buf)? {
        let data = match tag {
            Tag::DoAbc(data) => data,
            Tag::DoAbc2(do_abc) => do_abc.data,
            _ => continue,
        };
        if let Ok(abc) = swf::avm2::read::Reader::new(data).read() {
            visit(abc);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_oversized_swf_header() {
        let mut fake = b"CWS\x0a".to_vec();
        fake.extend_from_slice(&(MAX_SWF_BYTES as u32 + 1).to_le_bytes());
        let err = visit_abcs(&fake, |_| {}).unwrap_err();
        assert!(err.contains("too large"), "{err}");
    }

    #[test]
    fn reads_past_a_tag_that_cant_be_parsed() {
        let label = |text| {
            Tag::FrameLabel(swf::FrameLabel {
                label: swf::SwfStr::from_utf8_str(text),
                is_anchor: false,
            })
        };
        let header = swf::Header::default_with_swf_version(15);
        // DefineSound (14) with the sound format 15, which doesn't exist.
        let bad_sound = Tag::Unknown {
            tag_code: 14,
            data: &[1, 0, 0xF0, 0, 0, 0, 0],
        };
        let tags = [label("Enter"), Tag::ShowFrame, bad_sound, label("r2"), Tag::ShowFrame];
        let mut bytes = Vec::new();
        swf::write_swf(&header, &tags, &mut bytes).unwrap();

        let buf = swf::decompress_swf(&bytes[..]).unwrap();
        assert!(swf::parse_swf(&buf).is_err());
        assert_eq!(
            read_tags(&buf).unwrap(),
            [label("Enter"), Tag::ShowFrame, label("r2"), Tag::ShowFrame]
        );
        let cells = crate::map_pads::scan(&bytes).unwrap().cells;
        let names: Vec<&str> = cells.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Enter", "r2"]);

        // A download that stopped short isn't taken for a map with fewer cells.
        let mut cut = swf::decompress_swf(&bytes[..]).unwrap();
        cut.data.truncate(cut.data.len() - 2);
        assert!(read_tags(&cut).is_err(), "no End tag");
        cut.data.truncate(cut.data.len() - 4);
        assert!(read_tags(&cut).is_err(), "cut inside the label r2");
    }
}
