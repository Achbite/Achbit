use super::{FileIdentity, LaunchImage, EXECUTABLE};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const PARENT: &str = "Achbit-Test.app";
const HELPER: &str = "Contents/Helpers/Achbit Computer Use.app";
const RESOURCE: &str = "Contents/Resources/revision";

fn write_app(app: &Path, executable: &str, identifier: &str, binary: &str) {
    let contents = app.join("Contents");
    fs::create_dir_all(contents.join("MacOS")).unwrap();
    fs::create_dir(contents.join("Resources")).unwrap();
    let plist = format!(
        r#"<plist version="1.0"><dict>
        <key>CFBundleExecutable</key><string>{executable}</string>
        <key>CFBundleIdentifier</key><string>{identifier}</string>
        <key>CFBundlePackageType</key><string>APPL</string>
        <key>CFBundleVersion</key><string>1</string>
        </dict></plist>"#
    );
    fs::write(contents.join("Info.plist"), plist).unwrap();
    let main = contents.join("MacOS").join(executable);
    fs::copy(binary, &main).unwrap();
    fs::set_permissions(main, fs::Permissions::from_mode(0o755)).unwrap();
}

fn signed_package(directory: &Path, binary: &str) -> PathBuf {
    signed_package_with_helper(directory, HELPER, binary)
}

fn signed_package_with_helper(directory: &Path, relative_helper: &str, binary: &str) -> PathBuf {
    let parent = directory.join(PARENT);
    let helper = parent.join(relative_helper);
    write_app(
        &parent,
        "Achbit-Test",
        "com.achbit.fixture.parent",
        "/usr/bin/true",
    );
    write_app(
        &helper,
        "Achbit-Computer-Use",
        "com.achbit.fixture.helper",
        binary,
    );
    fs::write(helper.join(RESOURCE), binary).unwrap();
    for app in [&helper, &parent] {
        let output = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(app)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    helper
}

fn pin(source: &Path, cache: &Path) -> io::Result<LaunchImage> {
    LaunchImage::pin_in(source, FileIdentity::at(&source.join(EXECUTABLE))?, cache)
}

fn replace_installation(root: &Path) {
    fs::rename(root.join("installed"), root.join("previous")).unwrap();
    fs::rename(root.join("update"), root.join("installed")).unwrap();
}

fn inode(path: &Path) -> u64 {
    fs::metadata(path).unwrap().ino()
}

#[test]
fn separate_hosts_and_restart_reuse_the_signed_bundle_and_executable() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let source = signed_package(&root.path().join("installed"), "/usr/bin/true");
    let first = pin(&source, &cache).unwrap();
    let app = first.app.clone();
    let parent = app.ancestors().find(|p| p.ends_with(PARENT)).unwrap();
    assert!(parent.starts_with(&cache));
    assert_eq!(app, parent.join(HELPER));
    let parent_inode = inode(parent);
    let helper_inode = inode(&app);
    let executable_inode = inode(&app.join(EXECUTABLE));

    let concurrent = pin(&source, &cache).unwrap();
    assert_eq!(concurrent.app, app);
    drop(first);
    drop(concurrent);

    // A reinstall can replace on-disk inodes without changing signed content.
    let installed = root.path().join("installed");
    let update = root.path().join("update");
    let copy = Command::new("/bin/cp")
        .arg("-ac")
        .arg(&installed)
        .arg(&update)
        .output()
        .unwrap();
    assert!(
        copy.status.success(),
        "{}",
        String::from_utf8_lossy(&copy.stderr)
    );
    let previous_source_inode = inode(&source.join(EXECUTABLE));
    replace_installation(root.path());
    assert_ne!(inode(&source.join(EXECUTABLE)), previous_source_inode);
    let restarted = pin(&source, &cache).unwrap();
    assert_eq!(restarted.app, app);
    assert_eq!(inode(parent), parent_inode);
    assert_eq!(inode(&app), helper_inode);
    assert_eq!(inode(&app.join(EXECUTABLE)), executable_inode);
}

#[test]
fn update_waits_for_all_hosts_and_the_remaining_executor() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let source = signed_package(&root.path().join("installed"), "/usr/bin/true");
    signed_package(&root.path().join("update"), "/usr/bin/false");
    let first = pin(&source, &cache).unwrap();
    let second = pin(&source, &cache).unwrap();
    let app = first.app.clone();
    let executable = app.join(EXECUTABLE);
    let original = fs::read(&executable).unwrap();

    replace_installation(root.path());
    drop(first);
    let busy = || {
        let error = pin(&source, &cache)
            .err()
            .expect("old image still has a lease");
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
        assert!(
            fs::read(&executable).unwrap() == original,
            "old executable was replaced while leased"
        );
    };
    busy();

    // The Host may disappear before its executor completes stream teardown.
    let mut executor = Command::new("/usr/bin/python3")
        .args([
            "-I",
            "-S",
            "-c",
            "import fcntl, sys
with open(sys.argv[1], 'rb') as image:
    fcntl.flock(image, fcntl.LOCK_SH | fcntl.LOCK_NB)
    print('R', end='', flush=True)
    sys.stdin.buffer.read(1)",
        ])
        .arg(&executable)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = [0];
    executor
        .stdout
        .take()
        .unwrap()
        .read_exact(&mut ready)
        .unwrap();
    assert_eq!(ready, *b"R");
    drop(second);
    busy();
    drop(executor.stdin.take());
    assert!(executor.wait().unwrap().success());

    let updated = pin(&source, &cache).unwrap();
    assert_eq!(updated.app, app);
    let new_binary = fs::read(source.join(EXECUTABLE)).unwrap();
    assert!(original != new_binary);
    assert!(fs::read(&executable).unwrap() == new_binary);
    let updated_inode = inode(&executable);
    drop(updated);
    assert_eq!(pin(&source, &cache).unwrap().app, app);
    assert_eq!(inode(&executable), updated_inode);
}

#[test]
fn invalid_update_preserves_the_previous_signed_bundle() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let source = signed_package(&root.path().join("installed"), "/usr/bin/true");
    let installed = pin(&source, &cache).unwrap();
    let app = installed.app.clone();
    let executable = app.join(EXECUTABLE);
    let previous_inode = inode(&executable);
    let previous_resource = fs::read(app.join(RESOURCE)).unwrap();
    drop(installed);

    let update = signed_package(&root.path().join("update"), "/usr/bin/false");
    fs::write(update.join(RESOURCE), "changed after signing").unwrap();
    replace_installation(root.path());
    assert!(pin(&source, &cache).is_err());
    assert_eq!(inode(&executable), previous_inode);
    assert_eq!(fs::read(app.join(RESOURCE)).unwrap(), previous_resource);
}

#[test]
fn versioned_installation_symlink_retains_the_logical_bundle_path() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    for (name, binary) in [
        ("Version1.app", "/usr/bin/true"),
        ("Version2.app", "/usr/bin/false"),
    ] {
        signed_package(root.path(), binary);
        fs::rename(root.path().join(PARENT), root.path().join(name)).unwrap();
    }
    let current = root.path().join("Current.app");
    let source = current.join(HELPER);
    std::os::unix::fs::symlink("Version1.app", &current).unwrap();
    let first = pin(&source, &cache).unwrap();
    let app = first.app.clone();
    assert!(app.ends_with(Path::new("Current.app").join(HELPER)));
    assert_eq!(
        fs::read_to_string(app.join(RESOURCE)).unwrap(),
        "/usr/bin/true"
    );
    drop(first);

    let next = root.path().join("Next.app");
    std::os::unix::fs::symlink("Version2.app", &next).unwrap();
    fs::rename(next, &current).unwrap();
    let second = pin(&source, &cache).unwrap();
    assert_eq!(second.app, app);
    assert_eq!(
        fs::read_to_string(app.join(RESOURCE)).unwrap(),
        "/usr/bin/false"
    );
}

#[test]
fn interrupted_non_atomic_update_restores_the_old_bundle_before_validating_source() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let source = signed_package(&root.path().join("installed"), "/usr/bin/true");
    let old = pin(&source, &cache).unwrap();
    let app = old.app.clone();
    let parent = app.ancestors().find(|p| p.ends_with(PARENT)).unwrap();
    let executable = app.join(EXECUTABLE);
    let parent_inode = inode(parent);
    let executable_inode = inode(&executable);
    drop(old);

    let staging = parent.parent().unwrap().join(".staging");
    fs::create_dir_all(&staging).unwrap();
    fs::rename(parent, staging.join(".previous")).unwrap();
    fs::write(source.join(RESOURCE), "changed after signing").unwrap();
    assert!(pin(&source, &cache).is_err());
    assert_eq!(inode(parent), parent_inode);
    assert_eq!(inode(&executable), executable_inode);
    assert_eq!(
        fs::read_to_string(app.join(RESOURCE)).unwrap(),
        "/usr/bin/true"
    );
}

#[test]
fn a_helper_alias_can_change_signed_layout_while_the_old_executor_is_leased() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let before = signed_package(&root.path().join("first"), "/usr/bin/true");
    let after = signed_package_with_helper(
        &root.path().join("second"),
        "Contents/Helpers/Renamed Helper.app",
        "/usr/bin/false",
    );
    let alias = root.path().join("current-helper");
    std::os::unix::fs::symlink(&before, &alias).unwrap();
    let first = pin(&alias, &cache).unwrap();
    let old_executable = first.app.join(EXECUTABLE);
    let old_inode = inode(&old_executable);
    let old_bytes = fs::read(&old_executable).unwrap();

    let next = root.path().join("next-helper");
    std::os::unix::fs::symlink(&after, &next).unwrap();
    fs::rename(next, &alias).unwrap();
    let second = pin(&alias, &cache).unwrap();
    // Each fixture nests its helper under the parent's Contents/Helpers/.
    let parents = [&first.app, &second.app].map(|helper| helper.ancestors().nth(3).unwrap());
    assert_ne!(
        parents[0].parent(),
        parents[1].parent(),
        "layouts must have separate launch slots"
    );
    for parent in parents {
        assert_eq!(parent.extension().unwrap(), "app");
    }
    assert_eq!(inode(&old_executable), old_inode);
    assert!(fs::read(&old_executable).unwrap() == old_bytes);
    assert!(
        fs::read(second.app.join(EXECUTABLE)).unwrap() == fs::read(after.join(EXECUTABLE)).unwrap()
    );
}
