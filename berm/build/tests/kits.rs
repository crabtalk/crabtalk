//! Which crates the build takes for a service's kits: each it compiled for the
//! guest in the service's own build, with a `crab.toml`.

use berm_abi::ABI_VERSION;
use berm_api::{Manifest, logo::Picture};
use std::{fs, path::Path};
use tempfile::TempDir;

/// Write `text` to `path` under `root`, creating its directories.
fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A crate `name` at `version` in `dir`, with `dependencies` as written.
fn package(root: &Path, dir: &str, name: &str, version: &str, dependencies: &str) {
    write(
        root,
        &format!("{dir}/Cargo.toml"),
        &format!(
            "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2024\"\n\n[dependencies]\n{dependencies}\n"
        ),
    );
    write(root, &format!("{dir}/src/lib.rs"), "#![no_std]\n");
}

/// The service in `root/service`, a cdylib depending on what `dependencies`
/// and `dev` name.
fn service(root: &Path, dependencies: &str, dev: &str) {
    write(
        root,
        "service/Cargo.toml",
        &format!(
            "[package]\nname = \"service\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n\n[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n\n[dependencies]\n{dependencies}\n\n[dev-dependencies]\n{dev}\n"
        ),
    );
    write(root, "service/src/lib.rs", "");
    write(
        root,
        "service/crab.toml",
        "[image]\nname = \"fixtures/service\"\n",
    );
}

/// A `crab.toml` a kit may not have, so taking the crate for a kit fails the
/// build naming it.
const NOT_A_KIT: &str = "id = \"invalid\"\n";

#[test]
fn a_kit_at_two_versions_is_refused() {
    let root = TempDir::new().unwrap();
    let root = root.path();
    service(
        root,
        "kit = { path = \"../kit1\" }\nother = { path = \"../other\" }",
        "",
    );
    package(root, "kit1", "kit", "0.1.0", "");
    write(
        root,
        "kit1/crab.toml",
        "[credentials.one]\ntitle = \"Key\"\nhosts = [\"api.example.com\"]\nsecrets = [{ name = \"ONE\", label = \"Key\" }]\n",
    );
    package(root, "kit2", "kit", "0.2.0", "");
    write(
        root,
        "kit2/crab.toml",
        "[credentials.two]\ntitle = \"Key\"\nhosts = [\"api.example.com\"]\nsecrets = [{ name = \"TWO\", label = \"Key\" }]\n",
    );
    package(
        root,
        "other",
        "other",
        "0.1.0",
        "kit = { path = \"../kit2\" }",
    );

    let error = berm_build::build(&root.join("service"), None).unwrap_err();
    assert!(
        error.to_string().contains("kit kit at two versions"),
        "{error:#}"
    );
}

#[test]
fn a_kit_behind_another_crate_is_found() {
    let root = TempDir::new().unwrap();
    let root = root.path();
    service(root, "facade = { path = \"../facade\" }", "");
    package(
        root,
        "facade",
        "facade",
        "0.1.0",
        "kit = { path = \"../kit\" }",
    );
    package(root, "kit", "kit", "0.1.0", "");
    write(root, "kit/crab.toml", NOT_A_KIT);

    let error = berm_build::build(&root.join("service"), None).unwrap_err();
    assert!(format!("{error:#}").contains("the kit kit"), "{error:#}");
}

#[test]
fn a_dev_dependency_is_no_kit() {
    let root = TempDir::new().unwrap();
    let root = root.path();
    service(root, "", "kit = { path = \"../kit\" }");
    package(root, "kit", "kit", "0.1.0", "");
    write(root, "kit/crab.toml", NOT_A_KIT);

    // Built past its kits, it is refused only for what it lacks itself.
    let error = berm_build::build(&root.join("service"), None).unwrap_err();
    assert!(format!("{error:#}").contains("no tools"), "{error:#}");
}

#[test]
fn a_service_without_a_cdylib_is_refused() {
    let root = TempDir::new().unwrap();
    let root = root.path();
    package(root, "service", "service", "0.1.0", "");
    write(
        root,
        "service/crab.toml",
        "[image]\nname = \"fixtures/service\"\n",
    );
    // Its own workspace, apart from the one the test runs in.
    let manifest = root.join("service/Cargo.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, text + "\n[workspace]\n").unwrap();

    let error = berm_build::build(&root.join("service"), None).unwrap_err();
    assert!(error.to_string().contains("builds no cdylib"), "{error:#}");
}

/// A service `name` in `root/name` whose only tool, `run`, is a record and an
/// export written by hand, depending on what `dependencies` names.
fn tooled(root: &Path, name: &str, dependencies: &str) {
    write(
        root,
        &format!("{name}/Cargo.toml"),
        &format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n\n[dependencies]\n{dependencies}\n"
        ),
    );
    let record = format!(
        r#"{{"tool":{{"name":"run","description":"d","parameters":{{"type":"object"}}}},"abi_version":{ABI_VERSION},"crate":"{name}"}}"#
    );
    write(
        root,
        &format!("{name}/src/lib.rs"),
        &format!(
            "#[used]\n#[unsafe(link_section = \".berm.abi\")]\nstatic RECORD: [u8; {}] = *br#\"{record}\"#;\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn berm_tool_run() {{}}\n",
            record.len()
        ),
    );
    write(
        root,
        &format!("{name}/crab.toml"),
        &format!("[image]\nname = \"fixtures/{name}\"\n"),
    );
}

/// The kits the finished image of the service in `dir` names.
fn kits(dir: &Path) -> Vec<String> {
    let image = berm_build::build(dir, None).unwrap();
    let manifest = Manifest::try_from(fs::read(image).unwrap().as_slice()).unwrap();
    manifest.kits.into_iter().map(|kit| kit.name).collect()
}

#[test]
fn each_service_is_credited_only_the_kits_its_own_features_link() {
    let root = TempDir::new().unwrap();
    let root = root.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nmembers = [\"a\", \"b\", \"facade\", \"kita\", \"kitb\"]\nresolver = \"3\"\n",
    );
    tooled(
        root,
        "a",
        "facade = { path = \"../facade\", features = [\"a\"] }",
    );
    tooled(
        root,
        "b",
        "facade = { path = \"../facade\", features = [\"b\"] }",
    );
    package(
        root,
        "facade",
        "facade",
        "0.1.0",
        "kita = { path = \"../kita\", optional = true }\nkitb = { path = \"../kitb\", optional = true }\n\n[features]\na = [\"dep:kita\"]\nb = [\"dep:kitb\"]",
    );
    package(root, "kita", "kita", "0.1.0", "");
    write(
        root,
        "kita/crab.toml",
        "[credentials.a]\ntitle = \"Key\"\nhosts = [\"api.example.com\"]\nsecrets = [{ name = \"A\", label = \"Key\" }]\n",
    );
    package(root, "kitb", "kitb", "0.1.0", "");
    write(
        root,
        "kitb/crab.toml",
        "[credentials.b]\ntitle = \"Key\"\nhosts = [\"api.example.com\"]\nsecrets = [{ name = \"B\", label = \"Key\" }]\n",
    );

    assert_eq!(kits(&root.join("a")), ["kita"]);
    assert_eq!(kits(&root.join("b")), ["kitb"]);
    // Built again with nothing changed, every crate is fresh.
    assert_eq!(kits(&root.join("a")), ["kita"]);
}

#[test]
fn builds_keep_the_services_logo_without_inheriting_dependency_logos() {
    let root = TempDir::new().unwrap();
    let root = root.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nmembers = [\"app\", \"provider\"]\nresolver = \"3\"\n",
    );
    tooled(root, "app", "provider = { path = \"../provider\" }");
    package(root, "provider", "provider", "0.1.0", "");
    write(root, "provider/src/lib.rs", "");
    let cargo = root.join("provider/Cargo.toml");
    fs::write(
        &cargo,
        fs::read_to_string(&cargo).unwrap() + "\n[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n",
    )
    .unwrap();
    write(
        root,
        "provider/crab.toml",
        "[image]\nname = \"fixtures/provider\"\nlogo = \"https://example.com/provider.svg\"\npublic = true\n",
    );

    let built = berm_build::build(&root.join("app"), None).unwrap();
    let manifest = Manifest::try_from(fs::read(built).unwrap().as_slice()).unwrap();
    assert!(manifest.logo.is_none());
    assert!(!manifest.public);

    write(
        root,
        "app/crab.toml",
        "[image]\nname = \"fixtures/app\"\nlogo = \"https://example.com/app.svg\"\npublic = true\n",
    );
    let built = berm_build::build(&root.join("app"), None).unwrap();
    let manifest = Manifest::try_from(fs::read(built).unwrap().as_slice()).unwrap();
    assert!(manifest.public);
    assert_eq!(
        manifest.logo.unwrap().as_str(),
        "https://example.com/app.svg"
    );

    write(root, "app/crab.toml", "[image]\nname = \"fixtures/app\"\n");
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
    write(root, "app/logo.svg", svg);
    let image = fs::read(berm_build::build(&root.join("app"), None).unwrap()).unwrap();
    let picture = Picture::from_image(&image).unwrap().unwrap();
    assert_eq!(picture.bytes, svg.as_bytes());
    assert_eq!(
        Manifest::try_from(image.as_slice()).unwrap().logo,
        Some(picture.logo().unwrap())
    );
}

#[test]
fn schedules_require_matching_cron_marks_and_no_tool_input() {
    let root = TempDir::new().unwrap();
    let root = root.path();
    tooled(root, "clock", "");
    let cargo = root.join("clock/Cargo.toml");
    fs::write(
        &cargo,
        fs::read_to_string(&cargo).unwrap() + "\n[workspace]\n",
    )
    .unwrap();
    for (schedule, expected) in [
        (
            "[schedules]\nmissing = \"* * * * *\"\n",
            "names missing tool missing",
        ),
        (
            "[schedules]\nrun = \"* * * * *\"\n",
            "which is not a cron tool",
        ),
    ] {
        write(root, "clock/crab.toml", schedule);
        let error = berm_build::build(&root.join("clock"), None).unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    }
    let record = format!(
        r#"{{"tool":{{"name":"run","description":"d","parameters":{{"type":"object"}},"cron":true,"access":"internal"}},"abi_version":{ABI_VERSION},"crate":"clock"}}"#
    );
    write(
        root,
        "clock/src/lib.rs",
        &format!(
            "#[used]\n#[unsafe(link_section = \".berm.abi\")]\nstatic RECORD: [u8; {}] = *br#\"{record}\"#;\n#[unsafe(no_mangle)]\npub extern \"C\" fn berm_tool_run() {{}}\n",
            record.len()
        ),
    );
    for (schedule, expected) in [
        ("", "needs a schedule in [schedules]"),
        (
            "[schedules]\nrun = { cron = \"* * * * *\", input = {} }\n",
            "cannot parse",
        ),
    ] {
        write(root, "clock/crab.toml", schedule);
        let error = berm_build::build(&root.join("clock"), None).unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    }
    write(
        root,
        "clock/crab.toml",
        "[schedules]\nrun = \"* * * * *\"\n",
    );
    let built = berm_build::build(&root.join("clock"), None).unwrap();
    let manifest = Manifest::try_from(fs::read(built).unwrap().as_slice()).unwrap();
    assert_eq!(manifest.crons["run"], "* * * * *");
}
