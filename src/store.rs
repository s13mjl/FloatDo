//! 任务数据存储 —— 与旧版数据格式完全兼容。
//! 字段：id / title / completed / created_at / due_date（可选），JSON 数组，UTF-8，两空格缩进。

use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub completed: bool,
    #[serde(rename = "created_at")]
    pub created_at: String,
    /// 设定的日期（YYYY-MM-DD）。未设定时为 None：文件里不写该字段，卡片上也不显示。
    #[serde(rename = "due_date", default, skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
    /// 重要性：0 默认（不显示）、1 重要、2 非常重要。
    #[serde(rename = "priority", default, skip_serializing_if = "priority_is_zero")]
    pub priority: u8,
}

fn priority_is_zero(p: &u8) -> bool {
    *p == 0
}

/// 今天的日期（YYYY-MM-DD）。未设定日期的任务用它参与排序，随系统日期动态变化。
pub fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

/// "2026-11-08" → 卡片上显示的 "26-11-08"（只显示日期，不显示时间）。
pub fn short_date(iso: &str) -> String {
    NaiveDate::parse_from_str(iso, "%Y-%m-%d")
        .map(|d| d.format("%y-%m-%d").to_string())
        .unwrap_or_else(|_| iso.to_string())
}

impl Task {
    /// 卡片右侧显示的日期；未设定日期则不显示。
    pub fn display_date(&self) -> Option<String> {
        self.due_date.as_deref().map(short_date)
    }

    /// 重要性等级（0/1/2，越界按 2 处理）。
    pub fn level(&self) -> u8 {
        self.priority.min(2)
    }
}

pub struct TaskStore {
    file_path: PathBuf,
    tasks: Vec<Task>,
    /// 撤销/重做历史（整表快照，任务量小，实现简单且不会漏状态）。
    undo_stack: Vec<Vec<Task>>,
    redo_stack: Vec<Vec<Task>>,
}

/// 历史最多保留的步数。
const MAX_HISTORY: usize = 100;

impl TaskStore {
    /// 任务数据放在 %APPDATA%\FloatDo\tasks.json；
    /// 首次启动且新位置没有文件时，自动读取 exe 同目录的旧 tasks.txt 并复制过来。
    pub fn new() -> Self {
        let file_path = crate::settings::data_dir().join("tasks.json");
        let mut store = Self::empty_at(file_path);
        if !store.file_path.exists() {
            store.migrate_legacy();
        }
        store.load();
        store
    }

    fn empty_at(file_path: PathBuf) -> Self {
        TaskStore {
            file_path,
            tasks: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    /// 旧版任务文件所在位置：exe 同目录的 tasks.txt。
    fn legacy_path() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        if dir.as_os_str().is_empty() {
            None
        } else {
            Some(dir.join("tasks.txt"))
        }
    }

    /// 把旧版 tasks.txt 的数据复制到新位置；旧文件保持不动，迁移失败不影响旧文件。
    fn migrate_legacy(&mut self) {
        let Some(legacy) = Self::legacy_path() else {
            return;
        };
        if !legacy.exists() {
            return;
        }
        if let Some(tasks) = Self::parse_tasks(&legacy) {
            self.tasks = tasks;
            if self.save().is_err() {
                self.tasks.clear();
            }
        }
    }

    fn sibling_path(&self, suffix: &str) -> PathBuf {
        let mut name = self
            .file_path
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_default();
        name.push(suffix);
        self.file_path.with_file_name(name)
    }

    fn backup_path(&self) -> PathBuf {
        self.sibling_path(".bak")
    }

    fn temp_path(&self) -> PathBuf {
        self.sibling_path(".tmp")
    }

    /// 读取并解析一个任务文件；不存在、读失败或不是合法 JSON 数组都返回 None。
    /// 解析前去掉 UTF-8 BOM，兼容记事本另存为「UTF-8 带 BOM」的文件。
    fn parse_tasks(path: &Path) -> Option<Vec<Task>> {
        let text = fs::read_to_string(path).ok()?;
        let text = text.trim_start_matches('\u{feff}');
        serde_json::from_str::<Vec<Task>>(text).ok()
    }

    pub fn load(&mut self) {
        self.tasks = Vec::new();
        match Self::parse_tasks(&self.file_path) {
            Some(tasks) => self.tasks = tasks,
            None => {
                // 主文件存在但解析失败：先改名保留现场，再回退到 .bak
                if self.file_path.exists() {
                    let ts = Local::now().format("%Y%m%d-%H%M%S");
                    let stem = self
                        .file_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("tasks");
                    let ext = self
                        .file_path
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("json");
                    let corrupt = self
                        .file_path
                        .with_file_name(format!("{}.corrupt-{}.{}", stem, ts, ext));
                    let _ = fs::rename(&self.file_path, &corrupt);
                }
                if let Some(tasks) = Self::parse_tasks(&self.backup_path()) {
                    self.tasks = tasks;
                }
            }
        }
    }

    /// 原子保存：先写临时文件，再把当前有效文件备份为 .bak，最后重命名替换。
    /// 任一步失败都会返回可读的错误信息，调用方负责提示用户。
    pub fn save(&self) -> Result<(), String> {
        let text = serde_json::to_string_pretty(&self.tasks).map_err(|e| e.to_string())?;
        if let Some(dir) = self.file_path.parent() {
            if !dir.as_os_str().is_empty() {
                fs::create_dir_all(dir).map_err(|e| format!("创建数据目录失败：{}", e))?;
            }
        }
        let tmp = self.temp_path();
        fs::write(&tmp, &text).map_err(|e| format!("写入临时文件失败：{}", e))?;

        // 只有当前主文件仍是有效 JSON 时才更新备份，避免用损坏文件盖掉可用备份
        if Self::parse_tasks(&self.file_path).is_some() {
            if let Err(e) = fs::copy(&self.file_path, self.backup_path()) {
                let _ = fs::remove_file(&tmp);
                return Err(format!("备份任务文件失败：{}", e));
            }
        }

        if let Err(e) = fs::rename(&tmp, &self.file_path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("替换任务文件失败：{}", e));
        }
        Ok(())
    }

    /// 在修改任务前记录快照，供撤销使用。
    fn record(&mut self) {
        self.undo_stack.push(self.tasks.clone());
        if self.undo_stack.len() > MAX_HISTORY {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    /// 撤销上一步修改；Ok(true) 表示数据已改变，Err 表示已改内存但落盘失败。
    pub fn undo(&mut self) -> Result<bool, String> {
        if let Some(prev) = self.undo_stack.pop() {
            self.redo_stack
                .push(std::mem::replace(&mut self.tasks, prev));
            self.save()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// 重做被撤销的修改；Ok(true) 表示数据已改变，Err 表示已改内存但落盘失败。
    pub fn redo(&mut self) -> Result<bool, String> {
        if let Some(next) = self.redo_stack.pop() {
            self.undo_stack
                .push(std::mem::replace(&mut self.tasks, next));
            self.save()?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn add(
        &mut self,
        title: &str,
        due_date: Option<&str>,
        priority: u8,
    ) -> Result<Task, String> {
        self.record();
        let now = chrono::Local::now();
        let task = Task {
            id: now.format("%Y%m%d%H%M%S%.6f").to_string(),
            title: title.to_string(),
            completed: false,
            created_at: now.format("%Y-%m-%d %H:%M:%S").to_string(),
            due_date: due_date.map(|d| d.to_string()),
            priority: priority.min(2),
        };
        self.tasks.push(task.clone());
        self.save()?;
        Ok(task)
    }

    pub fn toggle(&mut self, id: &str) -> Result<bool, String> {
        if self.tasks.iter().any(|t| t.id == id) {
            self.record();
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                t.completed = !t.completed;
            }
            self.save()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// 修改已有任务的标题、日期与重要性；未找到返回 Ok(false)。
    pub fn update(
        &mut self,
        id: &str,
        title: &str,
        due_date: Option<&str>,
        priority: u8,
    ) -> Result<bool, String> {
        if self.tasks.iter().any(|t| t.id == id) {
            self.record();
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                t.title = title.to_string();
                t.due_date = due_date.map(|d| d.to_string());
                t.priority = priority.min(2);
            }
            self.save()?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn delete(&mut self, id: &str) -> Result<bool, String> {
        if self.tasks.iter().any(|t| t.id == id) {
            self.record();
            self.tasks.retain(|t| t.id != id);
            self.save()?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn count(&self) -> usize {
        self.tasks.len()
    }

    /// 列表视图排序规则：
    /// 1) 未完成的任务全部排在已完成任务之上；
    /// 2) 两个分区内部规则相同：非常重要置顶，彼此按日期升序、同日按添加先后；
    /// 3) 其余任务按日期升序，同一天里「重要」排在「默认」之前，同级按添加先后；
    /// 4) 未设定日期的任务按「今天」参与排序。
    pub fn all(&self) -> Vec<Task> {
        let today = today();
        let mut tasks = self.tasks.clone();
        tasks.sort_by_cached_key(|t| {
            let lvl = t.level();
            let group = if lvl == 2 { 0u8 } else { 1u8 };
            let sub = if lvl == 1 { 0u8 } else { 1u8 };
            (
                t.completed,
                group,
                t.due_date.clone().unwrap_or_else(|| today.clone()),
                sub,
            )
        });
        tasks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "floatdo_test_{}_{}_{}",
            name,
            std::process::id(),
            n
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn task(id: &str, completed: bool, due: Option<&str>, priority: u8) -> Task {
        Task {
            id: id.to_string(),
            title: format!("任务{}", id),
            completed,
            created_at: "2026-12-01 10:00:00".to_string(),
            due_date: due.map(|d| d.to_string()),
            priority,
        }
    }

    #[test]
    fn short_date_formats_and_falls_back() {
        assert_eq!(short_date("2026-11-08"), "26-11-08");
        assert_eq!(short_date("不是日期"), "不是日期");
    }

    #[test]
    fn all_sorts_by_completion_priority_date_and_insertion_order() {
        let base = NaiveDate::parse_from_str(&today(), "%Y-%m-%d").unwrap();
        let d = |days: i64| (base + Duration::days(days)).format("%Y-%m-%d").to_string();
        let yesterday = d(-1);
        let tomorrow = d(1);
        let today_s = today();

        let store = TaskStore {
            file_path: PathBuf::from("unused.json"),
            tasks: vec![
                task("A", false, None, 0),
                task("B", true, Some(&yesterday), 2),
                task("C", false, Some(&tomorrow), 2),
                task("D", false, Some(&today_s), 1),
                task("E", false, Some(&today_s), 0),
                task("F", false, Some(&yesterday), 0),
                task("G", false, Some(&yesterday), 2),
                task("H", true, None, 0),
            ],
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        };
        let ids: Vec<String> = store.all().into_iter().map(|t| t.id).collect();
        // 未完成在上；非常重要置顶并按日期升序；其余按日期升序，同日重要在前、同级保持添加先后；
        // 未设定日期按今天参与排序；已完成区同样非常重要置顶。
        assert_eq!(ids, ["G", "C", "F", "D", "A", "E", "B", "H"]);
    }

    #[test]
    fn save_is_atomic_and_keeps_backup() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("tasks.json");
        let mut store = TaskStore::empty_at(path.clone());
        store.add("第一条", Some("2026-12-24"), 1).unwrap();
        assert!(path.exists());
        assert!(!store.temp_path().exists());
        store.add("第二条", None, 0).unwrap();
        assert!(store.backup_path().exists());
        assert!(!store.temp_path().exists());

        let mut loaded = TaskStore::empty_at(path.clone());
        loaded.load();
        assert_eq!(loaded.count(), 2);
        let titles: Vec<String> = loaded.all().into_iter().map(|t| t.title).collect();
        assert!(titles.contains(&"第一条".to_string()));
        assert!(titles.contains(&"第二条".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_accepts_utf8_bom() {
        let dir = temp_dir("bom");
        let path = dir.join("tasks.json");
        let json = serde_json::to_string_pretty(&vec![task("1", false, None, 0)]).unwrap();
        fs::write(&path, format!("\u{feff}{}", json)).unwrap();
        let mut store = TaskStore::empty_at(path);
        store.load();
        assert_eq!(store.count(), 1);
        assert_eq!(store.all()[0].id, "1");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_is_preserved_and_recovered_from_backup() {
        let dir = temp_dir("corrupt");
        let path = dir.join("tasks.json");
        let mut store = TaskStore::empty_at(path.clone());
        store.add("第一条", None, 0).unwrap();
        store.add("第二条", None, 0).unwrap();
        // 此时 tasks.json.bak 里是只有第一条的有效快照
        fs::write(&path, "[").unwrap();

        let mut recovered = TaskStore::empty_at(path.clone());
        recovered.load();
        assert_eq!(recovered.count(), 1);
        assert_eq!(recovered.all()[0].title, "第一条");
        assert!(!path.exists(), "损坏文件应被改名保留现场");
        let has_corrupt = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).any(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.starts_with("tasks.corrupt-") && name.ends_with(".json")
        });
        assert!(has_corrupt, "应留下 tasks.corrupt-<时间戳>.json 现场文件");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_failure_returns_readable_error() {
        let dir = temp_dir("fail");
        let blocker = dir.join("blocker");
        fs::write(&blocker, "not a directory").unwrap();
        let mut store = TaskStore::empty_at(blocker.join("tasks.json"));
        let err = store.add("无法保存", None, 0).unwrap_err();
        assert!(err.contains("创建数据目录失败"), "错误信息应可读：{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_redo_restores_task_snapshots() {
        let dir = temp_dir("undo");
        let path = dir.join("tasks.json");
        let mut store = TaskStore::empty_at(path);
        store.add("一", None, 0).unwrap();
        store.add("二", None, 0).unwrap();
        assert!(store.undo().unwrap());
        assert_eq!(store.count(), 1);
        assert!(store.redo().unwrap());
        assert_eq!(store.count(), 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
