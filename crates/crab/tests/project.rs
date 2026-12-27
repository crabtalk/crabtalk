use crabtalk::project::Selection;
use std::{env, fs, path::Path};

#[test]
fn a_workspace_member_is_read_from_inside_its_own_folder() {
    let root = tempfile::tempdir().unwrap();
    let member = root.path().join("hello");
    fs::create_dir_all(member.join("src")).unwrap();
    fs::write(
        root.path().join("Cargo.toml"),
        "[workspace]\nmembers = [\"hello\"]\n\n[workspace.package]\nversion = \"1.2.3\"\n",
    )
    .unwrap();
    fs::write(
        member.join("Cargo.toml"),
        "[package]\nname = \"hello\"\nversion.workspace = true\n\n[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n",
    )
    .unwrap();
    fs::write(member.join("src/lib.rs"), "").unwrap();
    fs::write(member.join("crab.toml"), "").unwrap();
    env::set_current_dir(&member).unwrap();

    let selected = Selection::read(Path::new("."), &[], true).unwrap();
    assert_eq!(selected.services.len(), 1);
    assert_eq!(selected.services[0].name().unwrap(), "hello");
    assert_eq!(selected.services[0].version().unwrap(), "1.2.3");
}
