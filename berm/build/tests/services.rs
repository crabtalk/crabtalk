//! Built service images and the libraries they link.
use berm_api::Manifest;
use berm_build::fixture;

fn manifest(package: &str) -> Manifest {
    Manifest::try_from(fixture::image(package).unwrap().as_slice()).unwrap()
}

#[test]
fn a_library_without_a_project_file_adds_nothing_to_the_manifest() {
    assert_eq!(manifest("berm-feed").database_size, 64 << 20);
    let linked = manifest("berm-linked-services");
    assert!(linked.kits.is_empty());
    assert_eq!(
        linked
            .tools
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>(),
        ["inspect"]
    );
    assert_eq!(
        linked.deps.secrets,
        ["GITHUB_TOKEN", "UPSTASH_REDIS_REST_TOKEN"]
    );
    assert_eq!(
        linked.deps.http.fetch,
        ["api.github.com", "your-database.upstash.io"]
    );
    assert!(!linked.keeps_database());
    assert_eq!(linked.buffer, berm_api::DEFAULT_BUFFER);
    assert_eq!(linked.deps.unset(&[]), ["UPSTASH_REDIS_REST_TOKEN"]);
}
