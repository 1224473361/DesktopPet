//! 配置持久化：exe 同级 pet_config.json，保存用户选择的动画目录（多选）。
//! 手写极简 JSON 解析，避免 serde 依赖增大体积。
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct Config {
    /// 轮播动画目录（每个目录下的 *.webm 参与随机轮播）
    pub idle_dirs: Vec<PathBuf>,
    /// 点击动画目录（点击时从这些目录随机取一个 webm 播放）
    pub click_dirs: Vec<PathBuf>,
    /// 是否隐藏内置动画（默认 false：内置 1 段作为兜底）
    pub disable_builtin: bool,
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|x| x.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_path() -> PathBuf {
    exe_dir().join("pet_config.json")
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 从 JSON 文本里提取某个 key 对应的字符串数组。
fn parse_string_array(json: &str, key: &str) -> Vec<PathBuf> {
    let mut result = Vec::new();
    let needle = format!("\"{}\"", key);
    let Some(kpos) = json.find(&needle) else {
        return result;
    };
    let rest = &json[kpos + needle.len()..];
    let Some(lb) = rest.find('[') else {
        return result;
    };
    let rest = &rest[lb + 1..];
    let bytes = rest.as_bytes();
    let (mut i, mut n) = (0usize, bytes.len());
    while i < n {
        // 跳空白
        while i < n && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= n {
            break;
        }
        if bytes[i] == b']' {
            break;
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        if bytes[i] != b'"' {
            // 非法内容，跳到下一个引号或结束
            while i < n && bytes[i] != b'"' && bytes[i] != b']' {
                i += 1;
            }
            continue;
        }
        // 解析 JSON 字符串
        i += 1;
        let mut s = String::new();
        while i < n {
            let c = bytes[i];
            if c == b'"' {
                i += 1;
                break;
            }
            if c == b'\\' && i + 1 < n {
                i += 1;
                match bytes[i] {
                    b'"' => s.push('"'),
                    b'\\' => s.push('\\'),
                    b'n' => s.push('\n'),
                    b'r' => s.push('\r'),
                    b't' => s.push('\t'),
                    b'u' if i + 4 < n => {
                        let hex = &rest[i + 1..i + 5];
                        if let Ok(v) = u32::from_str_radix(hex, 16) {
                            if let Some(ch) = char::from_u32(v) {
                                s.push(ch);
                            }
                        }
                        i += 4;
                    }
                    other => s.push(other as char),
                }
            } else {
                // UTF-8 字节：按 char 边界推进
                let ch = rest[i..].chars().next().unwrap();
                s.push(ch);
                i += ch.len_utf8() - 1;
            }
            i += 1;
        }
        if !s.is_empty() {
            result.push(PathBuf::from(OsString::from(s)));
        }
    }
    result
}

fn parse_bool(json: &str, key: &str) -> bool {
    let needle = format!("\"{}\"", key);
    if let Some(kpos) = json.find(&needle) {
        let rest = &json[kpos + needle.len()..];
        if let Some(cp) = rest.find(':') {
            let v = rest[cp + 1..].trim_start();
            return v.starts_with("true");
        }
    }
    false
}

impl Config {
    pub fn load() -> Self {
        let path = config_path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        Self {
            idle_dirs: parse_string_array(&text, "idle_dirs"),
            click_dirs: parse_string_array(&text, "click_dirs"),
            disable_builtin: parse_bool(&text, "disable_builtin"),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let mut out = String::from("{\n  \"idle_dirs\": [\n");
        for (i, d) in self.idle_dirs.iter().enumerate() {
            out.push_str("    ");
            out.push_str(&json_escape(&d.to_string_lossy()));
            if i + 1 < self.idle_dirs.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  ],\n  \"click_dirs\": [\n");
        for (i, d) in self.click_dirs.iter().enumerate() {
            out.push_str("    ");
            out.push_str(&json_escape(&d.to_string_lossy()));
            if i + 1 < self.click_dirs.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  ],\n");
        out.push_str(&format!(
            "  \"disable_builtin\": {}\n}}\n",
            if self.disable_builtin { "true" } else { "false" }
        ));
        std::fs::write(config_path(), out)
    }

    /// 扫描所有配置目录，收集 webm 文件（不递归，只读目录一层）。
    pub fn collect_webm(dirs: &[PathBuf]) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                if p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("webm"))
                    .unwrap_or(false)
                {
                    files.push(p);
                }
            }
        }
        files.sort();
        files
    }
}

/// 判断路径是否为有效目录。
pub fn is_dir(p: &Path) -> bool {
    p.is_dir()
}
