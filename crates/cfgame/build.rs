//! The build identity two players' games compare before playing online:
//! the version plus the git commit (and "dirty" for uncommitted changes),
//! so different builds of the same version never play each other.

fn git(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let id = match git(&["rev-parse", "--short=12", "HEAD"]) {
        Some(hash) => {
            let dirty = git(&["status", "--porcelain", "--untracked-files=no", "--", "../.."]).is_some_and(|s| !s.is_empty());
            format!("{version}-{hash}{}", if dirty { "-dirty" } else { "" })
        }
        None => version,
    };
    println!("cargo:rustc-env=CFGAME_BUILD={id}");
    // Run again when the commit or the working tree changes (a commit that
    // touches no source file of this crate must still change the ID).
    for (flag, files) in [("--git-dir", &["HEAD", "index"][..]), ("--git-common-dir", &["packed-refs", "refs/heads"][..])] {
        if let Some(dir) = git(&["rev-parse", flag]) {
            for f in files {
                println!("cargo:rerun-if-changed={}", std::path::Path::new(&dir).join(f).display());
            }
        }
    }
    println!("cargo:rerun-if-changed=../../crates");
    println!("cargo:rerun-if-changed=../../Cargo.lock");
}
