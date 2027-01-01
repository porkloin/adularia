//! Hosts only take host files with a higher number, so a change without one would never reach them.
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, found);
        } else if !path.ends_with("host/README.md") && !path.ends_with("host/revision") {
            found.push(path);
        }
    }
}

#[test]
fn host_changes_raise_the_revision() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = vec![root.join("cosign.pub")];
    for dir in ["host", "crates/common/src", "crates/helper/src"] {
        files(&root.join(dir), &mut found);
    }
    found.sort();
    let mut hash = Sha256::new();
    for path in found {
        let name = path.strip_prefix(&root).unwrap().to_str().unwrap();
        let data = fs::read(&path).unwrap();
        hash.update(format!("{name}\0{}\0", data.len()));
        hash.update(data);
    }
    let hash = format!("{:x}", hash.finalize());
    let text = fs::read_to_string(root.join("host/revision")).unwrap();
    let (number, recorded) = text.trim().split_once(' ').unwrap();
    let next = number.parse::<u32>().unwrap() + 1;
    assert_eq!(
        recorded, hash,
        "what root runs has changed. Write this to host/revision, or keep the number if this branch already raised it: {next} {hash}"
    );
}
