use super::*;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, process::Command};
type Manifest = BTreeMap<PathBuf, String>;
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let v = cmd
        .current_dir(dir)
        .args(["-c", "core.hooksPath=NUL"])
        .args(args)
        .output()?;
    ensure!(
        v.status.success(),
        "Git 无法创建独立副本：{}",
        String::from_utf8_lossy(&v.stderr)
    );
    Ok(String::from_utf8(v.stdout)?.trim().to_owned())
}
fn check(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(!meta.is_symlink(), "不允许链接：{}", path.display());
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "不允许目录联接：{}",
            path.display()
        );
    }
    Ok(())
}
fn digest(p: &Path) -> Result<String> {
    let mut file = fs::File::open(p)?;
    let mut h = Sha256::new();
    std::io::copy(&mut file, &mut h)?;
    Ok(hex::encode(h.finalize()))
}
fn scan(root: &Path) -> Result<Manifest> {
    check(root)?;
    let mut todo = vec![PathBuf::new()];
    let mut map = Manifest::new();
    while let Some(dir) = todo.pop() {
        for item in fs::read_dir(root.join(&dir))? {
            let item = item?;
            let path = dir.join(item.file_name());
            let name = item.file_name().to_string_lossy().to_lowercase();
            if name.starts_with("target-") && item.path().join("CACHEDIR.TAG").exists() {
                continue;
            }
            if matches!(
                name.as_str(),
                ".git"
                    | "node_modules"
                    | "target"
                    | "dist"
                    | ".cache"
                    | ".venv"
                    | ".next"
                    | "__pycache__"
            ) || name == ".env"
                || name.starts_with(".env.")
                || name.ends_with(".pem")
                || name.ends_with(".key")
            {
                continue;
            }
            let abs = item.path();
            check(&abs)?;
            if item.file_type()?.is_dir() {
                todo.push(path);
            } else if item.file_type()?.is_file() {
                map.insert(path, digest(&abs)?);
            }
        }
    }
    Ok(map)
}
pub(super) struct CopyDir {
    pub dir: PathBuf,
    root: PathBuf,
    base: Manifest,
    git: bool,
}
impl CopyDir {
    pub fn create(project: &str, dir: PathBuf) -> Result<Self> {
        let root = Path::new(project);
        check(root)?;
        let root = fs::canonicalize(root)?;
        fs::create_dir_all(dir.parent().unwrap())?;
        check(dir.parent().unwrap())?;
        ensure!(
            !fs::canonicalize(dir.parent().unwrap())?.starts_with(&root) && !dir.exists(),
            "副本不能位于项目内"
        );
        let base = scan(&root)?;
        let repo = root.join(".git").exists();
        if repo && git(&root, &["rev-parse", "--verify", "HEAD"]).is_ok() {
            git(
                &root,
                &[
                    "worktree",
                    "add",
                    "--detach",
                    "--no-checkout",
                    dir.to_str().context("副本路径不可用")?,
                    "HEAD",
                ],
            )?;
            git(&dir, &["read-tree", "HEAD"])?;
        } else {
            fs::create_dir(&dir)?;
        }
        for (path, hash) in &base {
            let dst = dir.join(path);
            fs::create_dir_all(dst.parent().unwrap())?;
            fs::copy(root.join(path), &dst)?;
            ensure!(&digest(&dst)? == hash, "创建副本时原文件发生变化");
        }
        let git = repo && dir.join(".git").is_file();
        Ok(Self {
            dir,
            root,
            base,
            git,
        })
    }
    pub fn changes(&self) -> Result<(Manifest, Vec<String>, String)> {
        let next = scan(&self.dir)?;
        let mut files = vec![];
        let mut diff = String::new();
        for p in self
            .base
            .keys()
            .chain(next.keys().filter(|p| !self.base.contains_key(*p)))
        {
            if self.base.get(p) == next.get(p) {
                continue;
            }
            let file = p.to_string_lossy().to_string();
            files.push(file.clone());
            if diff.len() > 120000 {
                continue;
            }
            let read = |path: PathBuf, exists: bool| -> Option<String> {
                if !exists {
                    return Some(String::new());
                }
                if fs::metadata(&path).ok()?.len() > 512000 {
                    return None;
                }
                fs::read_to_string(path).ok()
            };
            if let (Some(a), Some(b)) = (
                read(self.root.join(p), self.base.contains_key(p)),
                read(self.dir.join(p), next.contains_key(p)),
            ) {
                let d = similar::TextDiff::from_lines(&a, &b)
                    .unified_diff()
                    .header(&format!("a/{file}"), &format!("b/{file}"))
                    .to_string();
                diff.extend(d.chars().take(50000));
            } else {
                diff.push_str(&format!("二进制或大文件 {file}\n"));
            }
        }
        Ok((next, files, diff))
    }
    fn verify(&self, path: &Path, expected: Option<&String>) -> Result<()> {
        ensure!(
            path.components()
                .all(|c| matches!(c, std::path::Component::Normal(_))),
            "非法路径"
        );
        let mut target = self.root.clone();
        check(&target)?;
        for part in path.iter() {
            target.push(part);
            if target.try_exists()? {
                check(&target)?;
            } else if fs::symlink_metadata(&target).is_ok() {
                bail!("路径包含无效链接")
            }
        }
        let actual = if target.try_exists()? {
            Some(digest(&target)?)
        } else {
            None
        };
        ensure!(
            actual.as_ref() == expected,
            "写回冲突，保留副本：{}",
            path.display()
        );
        Ok(())
    }
    pub fn apply(&self, next: &Manifest, files: &[String]) -> Result<()> {
        ensure!(scan(&self.dir)? == *next, "验收后副本发生变化，请重新检查");
        for file in files {
            let p = Path::new(file);
            self.verify(p, self.base.get(p))?;
        }
        let backup = self.dir.with_extension("backup");
        fs::create_dir(&backup)?;
        let mut done: Vec<PathBuf> = vec![];
        let result = (|| -> Result<()> {
            for file in files {
                let p = Path::new(file);
                let dest = self.root.join(p);
                let old = backup.join(p);
                if self.base.contains_key(p) {
                    fs::create_dir_all(old.parent().unwrap())?;
                    fs::copy(&dest, &old)?;
                }
                self.verify(p, self.base.get(p))?;
                if let Some(expected) = next.get(p) {
                    fs::create_dir_all(dest.parent().unwrap())?;
                    let tmp = dest.with_file_name(format!(".dsh-{}.tmp", uid()));
                    fs::copy(self.dir.join(p), &tmp)?;
                    ensure!(digest(&tmp)? == *expected, "验收后文件发生变化");
                    self.verify(p, self.base.get(p))?;
                    fs::rename(tmp, &dest)?;
                } else {
                    fs::remove_file(&dest)?;
                }
                done.push(p.to_path_buf());
            }
            Ok(())
        })();
        if result.is_err() {
            for p in done.iter().rev() {
                if self.verify(p, next.get(p)).is_err() {
                    continue;
                }
                let dest = self.root.join(p);
                if self.base.contains_key(p) {
                    let _ = fs::copy(backup.join(p), dest);
                } else {
                    let _ = fs::remove_file(dest);
                }
            }
        }
        result
    }
    pub fn cleanup(self) {
        if self.git {
            let _ = git(
                &self.root,
                &["worktree", "remove", "--force", &self.dir.to_string_lossy()],
            );
        } else if check(&self.dir).is_ok() {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn git_worktree_uses_dirty_baseline_and_retains_index() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("git-project");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]).unwrap();
        fs::write(root.join("a.txt"), "baseline").unwrap();
        git(&root, &["add", "a.txt"]).unwrap();
        git(
            &root,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "-qm",
                "init",
            ],
        )
        .unwrap();
        fs::write(root.join("a.txt"), "dirty").unwrap();
        fs::write(root.join("other.txt"), "untracked").unwrap();
        let copy = CopyDir::create(root.to_str().unwrap(), tmp.path().join("isolated")).unwrap();
        assert_eq!(fs::read_to_string(copy.dir.join("a.txt")).unwrap(), "dirty");
        assert_eq!(
            fs::read_to_string(copy.dir.join("other.txt")).unwrap(),
            "untracked"
        );
        fs::write(copy.dir.join("a.txt"), "updated").unwrap();
        let (n, f, _) = copy.changes().unwrap();
        assert_eq!(f, vec!["a.txt"]);
        copy.apply(&n, &f).unwrap();
        assert_eq!(git(&root, &["show", ":a.txt"]).unwrap(), "baseline");
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "updated");
        assert_eq!(
            fs::read_to_string(root.join("other.txt")).unwrap(),
            "untracked"
        );
        copy.cleanup();
        assert!(!tmp.path().join("isolated").exists());
    }
    #[test]
    fn concurrent_copies_keep_user_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("shop");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("user"), "dirty").unwrap();
        let a = CopyDir::create(root.to_str().unwrap(), tmp.path().join("a")).unwrap();
        let b = CopyDir::create(root.to_str().unwrap(), tmp.path().join("b")).unwrap();
        for copy in [&a, &b] {
            fs::write(copy.dir.join("user"), "new").unwrap();
            fs::write(copy.dir.join("new"), "text").unwrap();
        }
        let (n, f, d) = a.changes().unwrap();
        assert!(d.contains("dirty"));
        a.apply(&n, &f).unwrap();
        assert!(b.apply(&n, &f).is_err());
        assert_eq!(fs::read_to_string(root.join("user")).unwrap(), "new");
    }
}
