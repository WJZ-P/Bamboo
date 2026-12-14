//! 把当前 git 提交号编进库里，崩溃报告用它标出是哪一份构建。
//!
//! 取不到 git（源码包、没装 git、不在仓库里）时写 `unknown`，不让构建失败。
//!
//! Embed the current git commit into the library so a crash report can name the
//! build. When git is unavailable (source tarball, git missing, not a repo) the
//! value is `unknown` and the build still succeeds.

use std::{path::Path, process::Command};

fn revision(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let value = text.trim();
    (!value.is_empty() && !value.contains(['\n', '\r'])).then(|| value.to_owned())
}

fn watch(name: &str) {
    if let Some(path) = revision(&["rev-parse", "--git-path", name])
        && Path::new(&path).is_file()
    {
        println!("cargo:rerun-if-changed={path}");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // 独立工作树的 HEAD 和分支引用可以在不同目录，打包过的引用也可能没有单独文件。
    // Linked worktrees can store HEAD and its branch in different directories.
    // A packed branch need not have a loose reference yet.
    watch("HEAD");
    if let Some(branch) = revision(&["symbolic-ref", "-q", "HEAD"]) {
        watch(&branch);
        watch("packed-refs");
        watch("logs/HEAD");
    }
    let commit =
        revision(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=BAMBOO_GIT_COMMIT={commit}");
}
