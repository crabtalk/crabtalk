use berm_api::logo::{Kind, MAX_BYTES, Picture};
use std::fs;

const SVG: &[u8] = b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

#[test]
fn a_logo_beside_crab_toml_is_one_picture_of_the_kind_it_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    assert_eq!(Picture::beside(dir).unwrap(), None);

    fs::write(dir.join("logo.svg"), SVG).unwrap();
    let picture = Picture::beside(dir).unwrap().unwrap();
    assert_eq!((picture.kind, picture.bytes.as_slice()), (Kind::Svg, SVG));

    fs::write(dir.join("logo.png"), PNG).unwrap();
    assert!(Picture::beside(dir).is_err());

    fs::remove_file(dir.join("logo.svg")).unwrap();
    assert_eq!(Picture::beside(dir).unwrap().unwrap().kind, Kind::Png);

    fs::write(dir.join("logo.png"), SVG).unwrap();
    assert!(Picture::beside(dir).is_err());
}

#[test]
fn a_logo_past_the_limit_or_of_another_type_is_refused() {
    assert!(Picture::try_from(b"<html></html>".to_vec()).is_err());
    let mut large = PNG.to_vec();
    large.resize(MAX_BYTES, 0);
    assert!(Picture::try_from(large.clone()).is_ok());
    large.push(0);
    assert!(Picture::try_from(large).is_err());
}
