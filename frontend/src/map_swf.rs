//! Turu: reads a map SWF's tags, past the ones that can't be parsed.
//!
//! Some of AQW's maps have a broken tag that Flash and Ruffle skip (`/shadowfortress` has a sound
//! in a format that doesn't exist, `/frostvale` a bad text). `swf::parse_swf` gives up on the
//! whole file there, which would leave the map without cells, pads and items.

use swf::avm2::types::AbcFile;
use swf::extensions::ReadSwfExt;
use swf::read::Reader;
use swf::{SwfBuf, Tag};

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

/// The AS3 bytecode files of a map SWF, without those that can't be parsed.
pub(crate) fn read_abcs(swf_data: &[u8]) -> Result<Vec<AbcFile>, String> {
    let buf = swf::decompress_swf(swf_data).map_err(|e| format!("not a SWF: {e}"))?;
    let abcs = read_tags(&buf)?.into_iter().filter_map(|tag| match tag {
        Tag::DoAbc(data) => Some(data),
        Tag::DoAbc2(do_abc) => Some(do_abc.data),
        _ => None,
    });
    Ok(abcs
        .filter_map(|abc| swf::avm2::read::Reader::new(abc).read().ok())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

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
