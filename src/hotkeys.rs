use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_channel::Receiver;

use crate::config::{HotkeyAction, HotkeyBinding, HotkeyConfig};
use crate::platform;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeResult {
    Available,
    OccupiedByExternal,
    Unsupported(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistrationStatus {
    Unbound,
    Registered,
    OccupiedByExternal,
    Unsupported(String),
}

#[derive(Clone, Debug)]
pub enum ConflictReport {
    /// Not bound to any key yet.
    Unbound,
    /// Clean, globally available (and registered if active).
    Ok { is_registered: bool },
    /// Binding is not valid as a global hotkey (e.g., bare letter or Shift+letter).
    Invalid {
        reason: String,
        suggestions: Vec<HotkeyBinding>,
    },
    /// Conflicts with another Kip action inside the app.
    InternalConflict {
        conflicting_action: HotkeyAction,
        suggestions: Vec<HotkeyBinding>,
    },
    /// Hard-reserved by Windows or universal editing shortcuts (Ctrl+C, Win+L, etc.).
    SystemReserved {
        reason: String,
        suggestions: Vec<HotkeyBinding>,
    },
    /// Verified via Win32 `RegisterHotKey` (ERROR 1409) to be held by another running app right now!
    OccupiedByExternal {
        known_app_hint: Option<String>,
        suggestions: Vec<HotkeyBinding>,
    },
    /// Currently free on this machine, but commonly used by popular software (WeChat, QQ, Snipaste, etc.).
    CommonAppWarning {
        app_hint: String,
        is_registered: bool,
        suggestions: Vec<HotkeyBinding>,
    },
}

impl ConflictReport {
    pub fn is_blocking_conflict(&self) -> bool {
        matches!(
            self,
            ConflictReport::Invalid { .. }
                | ConflictReport::InternalConflict { .. }
                | ConflictReport::SystemReserved { .. }
                | ConflictReport::OccupiedByExternal { .. }
        )
    }

    pub fn is_warning(&self) -> bool {
        matches!(self, ConflictReport::CommonAppWarning { .. })
    }
}

type HotkeyStatusMap = HashMap<HotkeyAction, (Option<HotkeyBinding>, RegistrationStatus)>;

/// Manages live OS global hotkey registrations and tracks real-time registration results.
#[derive(Clone)]
pub struct GlobalHotkeyManager {
    inner: Arc<platform::GlobalHotkeyRuntime>,
    statuses: Arc<Mutex<HotkeyStatusMap>>,
    receiver: Receiver<HotkeyAction>,
}

impl GlobalHotkeyManager {
    pub fn start(initial: &HotkeyConfig) -> Self {
        let (tx, rx) = async_channel::unbounded();
        let runtime = Arc::new(platform::GlobalHotkeyRuntime::spawn(tx));
        let statuses = Arc::new(Mutex::new(HashMap::new()));
        let mgr = Self {
            inner: runtime,
            statuses,
            receiver: rx,
        };
        mgr.apply_config(initial);
        mgr
    }

    pub fn receiver(&self) -> Receiver<HotkeyAction> {
        self.receiver.clone()
    }

    /// Re-register all configured global hotkeys live and return per-action OS status.
    pub fn apply_config(&self, cfg: &HotkeyConfig) -> HashMap<HotkeyAction, RegistrationStatus> {
        let res = self.inner.reload(cfg);
        if let Ok(mut guard) = self.statuses.lock() {
            guard.clear();
            for action in HotkeyAction::ALL {
                let binding = cfg.get(action).cloned();
                let st = res
                    .get(&action)
                    .cloned()
                    .unwrap_or(RegistrationStatus::Unbound);
                guard.insert(action, (binding, st));
            }
        }
        res
    }

    pub fn current_status(
        &self,
        action: HotkeyAction,
    ) -> (Option<HotkeyBinding>, RegistrationStatus) {
        self.statuses
            .lock()
            .ok()
            .and_then(|m| m.get(&action).cloned())
            .unwrap_or((None, RegistrationStatus::Unbound))
    }

    /// Run full 3-layer smart conflict analysis on a candidate binding for `action`.
    pub fn analyze_candidate(
        &self,
        action: HotkeyAction,
        candidate: Option<&HotkeyBinding>,
        config: &HotkeyConfig,
    ) -> ConflictReport {
        let Some(binding) = candidate else {
            return ConflictReport::Unbound;
        };

        // 0. Structural validation: avoid breaking normal typing.
        if !binding.has_modifier() && !binding.is_function_key() {
            return ConflictReport::Invalid {
                reason: "全局快捷键需要搭配修饰键（Ctrl / Alt / Shift / Win）或使用 F1–F12 功能键"
                    .into(),
                suggestions: self.suggest_free_hotkeys(action, config, Some(binding)),
            };
        }
        if binding.shift
            && !binding.ctrl
            && !binding.alt
            && !binding.win
            && !binding.is_function_key()
        {
            return ConflictReport::Invalid {
                reason: "仅使用 Shift + 字母/数字会影响正常大小写输入，请加 Ctrl 或 Alt".into(),
                suggestions: self.suggest_free_hotkeys(action, config, Some(binding)),
            };
        }

        // Layer 1: App-internal duplicate check
        for other in HotkeyAction::ALL {
            if other != action
                && let Some(other_binding) = config.get(other)
                && other_binding == binding
            {
                return ConflictReport::InternalConflict {
                    conflicting_action: other,
                    suggestions: self.suggest_free_hotkeys(action, config, Some(binding)),
                };
            }
        }

        // Layer 2a: Hard OS-reserved or universal edit shortcuts
        if let Some(reason) = os_reserved_reason(binding) {
            return ConflictReport::SystemReserved {
                reason: reason.into(),
                suggestions: self.suggest_free_hotkeys(action, config, Some(binding)),
            };
        }

        // Layer 3: Real Win32 global hotkey occupancy check (self-ownership aware!)
        let (owned_binding, owned_status) = self.current_status(action);
        let is_already_owned_by_this_action = owned_binding.as_ref() == Some(binding);
        let known_app = common_app_hint(binding);

        if is_already_owned_by_this_action {
            match owned_status {
                RegistrationStatus::Registered => {
                    if let Some(hint) = known_app {
                        return ConflictReport::CommonAppWarning {
                            app_hint: hint.into(),
                            is_registered: true,
                            suggestions: self.suggest_free_hotkeys(action, config, Some(binding)),
                        };
                    }
                    return ConflictReport::Ok {
                        is_registered: true,
                    };
                }
                RegistrationStatus::OccupiedByExternal => {
                    return ConflictReport::OccupiedByExternal {
                        known_app_hint: known_app.map(String::from),
                        suggestions: self.suggest_free_hotkeys(action, config, Some(binding)),
                    };
                }
                RegistrationStatus::Unsupported(msg) => {
                    return ConflictReport::Invalid {
                        reason: msg,
                        suggestions: self.suggest_free_hotkeys(action, config, Some(binding)),
                    };
                }
                RegistrationStatus::Unbound => {}
            }
        }

        // Check if another Kip action currently holds this exact binding at the OS level
        let held_by_other_kip_action = HotkeyAction::ALL
            .into_iter()
            .any(|other| other != action && self.current_status(other).0.as_ref() == Some(binding));

        if !held_by_other_kip_action {
            match platform::probe_global_hotkey(binding) {
                ProbeResult::OccupiedByExternal => {
                    return ConflictReport::OccupiedByExternal {
                        known_app_hint: known_app.map(String::from),
                        suggestions: self.suggest_free_hotkeys(action, config, Some(binding)),
                    };
                }
                ProbeResult::Unsupported(reason) => {
                    return ConflictReport::Invalid {
                        reason,
                        suggestions: self.suggest_free_hotkeys(action, config, Some(binding)),
                    };
                }
                ProbeResult::Available => {}
            }
        }

        // Layer 2b: Non-blocking warning for popular Windows software shortcuts
        if let Some(hint) = known_app {
            return ConflictReport::CommonAppWarning {
                app_hint: hint.into(),
                is_registered: false,
                suggestions: self.suggest_free_hotkeys(action, config, Some(binding)),
            };
        }

        ConflictReport::Ok {
            is_registered: false,
        }
    }

    /// Analyze all configured Kip actions at once.
    pub fn analyze_all(&self, config: &HotkeyConfig) -> HashMap<HotkeyAction, ConflictReport> {
        let mut out = HashMap::new();
        for action in HotkeyAction::ALL {
            out.insert(
                action,
                self.analyze_candidate(action, config.get(action), config),
            );
        }
        out
    }

    /// Probe ergonomic candidate bindings live via Win32 and return up to 3 verified-free options!
    pub fn suggest_free_hotkeys(
        &self,
        action: HotkeyAction,
        config: &HotkeyConfig,
        exclude: Option<&HotkeyBinding>,
    ) -> Vec<HotkeyBinding> {
        let pool = candidate_pool_for(action);
        let mut suggestions = Vec::new();

        for cand in pool {
            if exclude == Some(&cand) {
                continue;
            }
            // Skip if already used in Kip config
            let used_internally = HotkeyAction::ALL
                .into_iter()
                .any(|a| config.get(a) == Some(&cand));
            if used_internally {
                continue;
            }
            // Skip reserved or common-app collision candidates so recommendations are ultra-clean
            if os_reserved_reason(&cand).is_some() || common_app_hint(&cand).is_some() {
                continue;
            }
            // Live OS probe!
            if platform::probe_global_hotkey(&cand) == ProbeResult::Available {
                suggestions.push(cand);
                if suggestions.len() >= 3 {
                    break;
                }
            }
        }

        suggestions
    }
}

fn candidate_pool_for(action: HotkeyAction) -> Vec<HotkeyBinding> {
    match action {
        HotkeyAction::ScreenshotOcr => vec![
            HotkeyBinding::new(false, true, false, false, "S"),
            HotkeyBinding::new(false, true, false, false, "Q"),
            HotkeyBinding::new(true, true, false, false, "S"),
            HotkeyBinding::new(false, true, true, false, "A"),
            HotkeyBinding::new(true, false, true, false, "X"),
            HotkeyBinding::new(false, false, false, false, "F2"),
            HotkeyBinding::new(false, false, false, false, "F4"),
        ],
        HotkeyAction::ToggleWindow => vec![
            HotkeyBinding::new(false, true, false, false, "K"),
            HotkeyBinding::new(false, true, false, false, "W"),
            HotkeyBinding::new(true, true, false, false, "K"),
            HotkeyBinding::new(false, true, false, false, "`"),
            HotkeyBinding::new(true, false, true, false, "K"),
        ],
        HotkeyAction::SelectionTranslate => vec![
            HotkeyBinding::new(false, true, false, false, "Q"),
            HotkeyBinding::new(false, true, false, false, "E"),
            HotkeyBinding::new(true, true, false, false, "Q"),
            HotkeyBinding::new(false, true, true, false, "Q"),
            HotkeyBinding::new(true, false, true, false, "E"),
        ],
        HotkeyAction::ClipboardTranslate => vec![
            HotkeyBinding::new(false, true, false, false, "D"),
            HotkeyBinding::new(false, true, false, false, "T"),
            HotkeyBinding::new(true, true, false, false, "D"),
            HotkeyBinding::new(false, true, true, false, "D"),
            HotkeyBinding::new(true, false, true, false, "T"),
        ],
        HotkeyAction::SilentOcrCopy => vec![
            HotkeyBinding::new(false, true, true, false, "S"),
            HotkeyBinding::new(false, true, true, false, "C"),
            HotkeyBinding::new(true, true, false, false, "O"),
            HotkeyBinding::new(false, true, false, false, "O"),
            HotkeyBinding::new(true, false, true, false, "O"),
        ],
        HotkeyAction::TogglePin => vec![
            HotkeyBinding::new(true, false, true, false, "P"),
            HotkeyBinding::new(false, true, true, false, "P"),
            HotkeyBinding::new(true, true, false, false, "P"),
            HotkeyBinding::new(false, true, false, false, "P"),
        ],
    }
}

fn os_reserved_reason(b: &HotkeyBinding) -> Option<&'static str> {
    let k = b.key.as_str();
    if b.ctrl && b.alt && !b.shift && !b.win && k == "DELETE" {
        return Some("Windows 系统安全保留键 (Ctrl+Alt+Delete)");
    }
    if b.win && !b.ctrl && !b.alt && !b.shift {
        return match k {
            "L" => Some("Windows 系统锁屏快捷键 (Win+L)"),
            "D" => Some("Windows 显示桌面快捷键 (Win+D)"),
            "E" => Some("Windows 打开资源管理器快捷键 (Win+E)"),
            "R" => Some("Windows 运行对话框快捷键 (Win+R)"),
            "V" => Some("Windows 系统剪贴板历史快捷键 (Win+V)"),
            "I" => Some("Windows 系统设置快捷键 (Win+I)"),
            "TAB" => Some("Windows 任务视图快捷键 (Win+Tab)"),
            _ => None,
        };
    }
    if b.win && b.shift && !b.ctrl && !b.alt && k == "S" {
        return Some("Windows 系统自带截图快捷键 (Win+Shift+S)");
    }
    if b.alt && !b.ctrl && !b.shift && !b.win && (k == "TAB" || k == "F4") {
        return Some("Windows 系统窗口切换/关闭保留快捷键");
    }
    if b.ctrl && b.shift && !b.alt && !b.win && k == "ESC" {
        return Some("Windows 任务管理器快捷键 (Ctrl+Shift+Esc)");
    }
    if b.ctrl && !b.alt && !b.shift && !b.win {
        return match k {
            "C" | "V" | "X" | "Z" | "Y" | "A" | "S" | "F" | "W" | "T" => {
                Some("全局拦截常用编辑/浏览器快捷键会导致其他软件无法正常使用，请加上 Alt 或 Shift")
            }
            _ => None,
        };
    }
    None
}

fn common_app_hint(b: &HotkeyBinding) -> Option<&'static str> {
    let k = b.key.as_str();
    if !b.ctrl && b.alt && !b.shift && !b.win && k == "A" {
        return Some("微信桌面端默认截图快捷键 (Alt+A)");
    }
    if b.ctrl && b.alt && !b.shift && !b.win && k == "A" {
        return Some("QQ / 钉钉默认截图快捷键 (Ctrl+Alt+A)");
    }
    if !b.ctrl && !b.alt && !b.shift && !b.win && k == "F1" {
        return Some("Snipaste 默认截图快捷键 (F1)");
    }
    if !b.ctrl && !b.alt && !b.shift && !b.win && k == "F3" {
        return Some("Snipaste 默认贴图快捷键 (F3)");
    }
    if b.ctrl && !b.alt && !b.shift && !b.win && k == "SPACE" {
        return Some("常见系统输入法中英切换快捷键 (Ctrl+Space)");
    }
    if !b.ctrl && b.alt && !b.shift && !b.win && k == "SPACE" {
        return Some("PowerToys Run / Windows 窗口菜单快捷键 (Alt+Space)");
    }
    if b.ctrl && !b.alt && b.shift && !b.win && k == "A" {
        return Some("部分浏览器/IDE 常用全局命令键 (Ctrl+Shift+A)");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_reserved_shortcuts_are_flagged() {
        assert!(os_reserved_reason(&HotkeyBinding::new(false, false, false, true, "L")).is_some());
        assert!(os_reserved_reason(&HotkeyBinding::new(false, false, true, true, "S")).is_some());
        assert!(os_reserved_reason(&HotkeyBinding::new(true, false, false, false, "C")).is_some());
        assert!(os_reserved_reason(&HotkeyBinding::new(false, true, false, false, "F4")).is_some());
        assert!(os_reserved_reason(&HotkeyBinding::new(false, true, false, false, "Q")).is_none());
    }

    #[test]
    fn common_chinese_desktop_app_shortcuts_are_recognized() {
        assert!(
            common_app_hint(&HotkeyBinding::new(false, true, false, false, "A"))
                .unwrap()
                .contains("微信")
        );
        assert!(
            common_app_hint(&HotkeyBinding::new(true, true, false, false, "A"))
                .unwrap()
                .contains("QQ")
        );
        assert!(
            common_app_hint(&HotkeyBinding::new(false, false, false, false, "F1"))
                .unwrap()
                .contains("Snipaste")
        );
        assert!(
            common_app_hint(&HotkeyBinding::new(true, false, false, false, "SPACE"))
                .unwrap()
                .contains("输入法")
        );
    }
}
