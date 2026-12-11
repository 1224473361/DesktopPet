//! 构建脚本：用 Windows SDK 的 rc.exe 把 resources.rc 编译成 .res 并链接进 exe，
//! 让可执行文件在资源管理器里显示自定义图标 + 版本信息。
//! 找不到 rc.exe 时优雅跳过（仅影响 exe 文件图标，不影响运行）。

use std::path::PathBuf;
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    // 1) 环境变量显式指定
    if let Ok(p) = std::env::var("RC_EXE") {
        let p = PathBuf::from(p);
        if p.exists() {
            return Some(p);
        }
    }
    // 2) PATH 中查找
    if let Ok(out) = Command::new("where").arg("rc").output() {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let p = PathBuf::from(line.trim());
            if p.exists() {
                return Some(p);
            }
        }
    }
    // 3) Windows Kits 10 下按版本号倒序查找 x64/rc.exe
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(&kits) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort_by(|a, b| b.file_name().cmp(&a.file_name())); // 新版本优先
        for v in versions {
            let x64 = v.join("x64").join("rc.exe");
            if x64.exists() {
                return Some(x64);
            }
            let x86 = v.join("x86").join("rc.exe");
            if x86.exists() {
                return Some(x86);
            }
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=resources.rc");
    println!("cargo:rerun-if-changed=resource-webm/favicon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let Some(rc) = find_rc_exe() else {
        println!("cargo:warning=未找到 rc.exe，跳过 exe 图标嵌入（不影响程序运行）");
        return;
    };

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let res = out.join("resources.res");
    let status = Command::new(&rc)
        .args([
            "/nologo",
            "/fo",
            res.to_str().unwrap(),
            "resources.rc",
        ])
        .status();

    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg={}", res.display());
            println!("cargo:warning=已嵌入 exe 图标与版本信息");
        }
        other => {
            println!("cargo:warning=rc.exe 编译资源失败: {:?}，跳过图标嵌入", other);
        }
    }
}
