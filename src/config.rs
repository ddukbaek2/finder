use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    /// 색인할 최상위 폴더들 (로컬 드라이브, \\NAS\공유폴더 모두 가능)
    pub roots: Vec<String>,
    /// 색인할 확장자 (점 없이)
    pub extensions: Vec<String>,
    /// 건너뛸 폴더: 이름만 쓰면 어디에 있든 그 이름의 폴더, 경로를 쓰면 그 경로 아래 전부
    pub excludes: Vec<String>,
    /// 파일 하나에서 읽을 최대 크기 (MB). 넘는 부분은 색인하지 않음
    pub max_file_mb: u64,
    pub port: u16,
    /// 0 이면 자동 갱신 안 함
    pub auto_rescan_minutes: u64,
    /// 동의어 묶음: [["자동차","차량","car"], ...]
    pub synonyms: Vec<Vec<String>>,
    /// 파일 읽기 동시 작업 수 (예전 설정, 지금은 cores 를 씀)
    pub io_threads: usize,
    /// 사용할 코어 수. 0 = 자동(전부)
    pub cores: usize,
}

pub fn cpu_count() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4)
}

impl Config {
    /// 실제로 쓸 코어 수
    pub fn cores_used(&self) -> usize {
        if self.cores == 0 {
            cpu_count()
        } else {
            self.cores.min(cpu_count()).max(1)
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            roots: vec![],
            extensions: vec!["txt".into()],
            excludes: default_excludes(),
            max_file_mb: 20,
            port: 7777,
            auto_rescan_minutes: 0,
            synonyms: vec![],
            io_threads: 32,
            cores: 0,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Config {
        match std::fs::read_to_string(path) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_else(|e| {
                eprintln!("config.json 읽기 실패, 기본값 사용: {e}");
                Config::default()
            }),
            Err(_) => Config::default(),
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn normalized(mut self) -> Config {
        self.roots = self
            .roots
            .iter()
            .map(|r| normalize_root(r))
            .filter(|r| !r.is_empty())
            .collect();
        self.roots.dedup();
        self.extensions = self
            .extensions
            .iter()
            .map(|e| e.trim().trim_start_matches('.').to_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        self.excludes = self.excludes.iter().map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect();
        self.synonyms = self
            .synonyms
            .iter()
            .map(|g| g.iter().map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect::<Vec<_>>())
            .filter(|g| g.len() >= 2)
            .collect();
        if self.max_file_mb == 0 {
            self.max_file_mb = 20;
        }
        if self.io_threads == 0 {
            self.io_threads = 32;
        }
        self
    }
}

/// OS 마다 기본으로 빼는 폴더 (이름만 쓰면 어디서든, 경로로 쓰면 그 아래 전부)
pub fn default_excludes() -> Vec<String> {
    let mut v: Vec<&str> = vec!["#recycle", "@eaDir", "@Recycle", ".Trash", ".Trashes"];
    if cfg!(windows) {
        v.extend(["$Recycle.Bin", "System Volume Information", "C:\\Windows"]);
    } else if cfg!(target_os = "macos") {
        v.extend([".Spotlight-V100", ".fseventsd", "/System", "/private/var", "/Library/Caches", "/dev", "/Volumes/Recovery"]);
    } else {
        v.extend(["/proc", "/sys", "/dev", "/run/lock", "/snap", "/var/lib/docker", "/var/cache", "lost+found"]);
    }
    v.into_iter().map(String::from).collect()
}

#[cfg(not(windows))]
pub fn normalize_root(r: &str) -> String {
    let mut s = r.trim().trim_matches('"').to_string();
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(h) = std::env::var_os("HOME") {
            s = format!("{}/{}", h.to_string_lossy().trim_end_matches('/'), rest);
        }
    }
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

#[cfg(windows)]
pub fn normalize_root(r: &str) -> String {
    let mut s = r.trim().trim_matches('"').replace('/', "\\");
    if s.len() == 2 && s.ends_with(':') {
        s.push('\\');
    }
    while s.len() > 3 && s.ends_with('\\') && !s.ends_with(":\\") {
        s.pop();
    }
    s
}
