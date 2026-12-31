//! Workspace policy shared by the startup coordinator and layout layer.
//! This module does not start or reparent processes by itself.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppKind {
    WeChat,
    Qq,
    ChatGpt,
}

pub const SUPPORTED_APPS: [AppKind; 3] = [AppKind::WeChat, AppKind::Qq, AppKind::ChatGpt];

impl AppKind {
    pub fn client_kind(self) -> crate::client::Kind {
        match self {
            Self::WeChat => crate::client::Kind::WeChat,
            Self::Qq => crate::client::Kind::Qq,
            Self::ChatGpt => crate::client::Kind::ChatGpt,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::WeChat => "微信",
            Self::Qq => "QQ",
            Self::ChatGpt => "ChatGPT",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceSettings {
    pub auto_start_wechat: bool,
    pub auto_start_qq: bool,
    pub auto_start_chatgpt: bool,
    pub split: bool,
    pub split_percent: u8,
    pub wechat_path: Option<String>,
    pub qq_path: Option<String>,
    pub clash_verge_path: Option<String>,
}

impl Default for WorkspaceSettings {
    fn default() -> Self {
        Self {
            auto_start_wechat: false,
            auto_start_qq: false,
            auto_start_chatgpt: false,
            split: false,
            split_percent: 50,
            wechat_path: None,
            qq_path: None,
            clash_verge_path: None,
        }
    }
}

impl WorkspaceSettings {
    pub fn auto_start(&self, app: AppKind) -> bool {
        match app {
            AppKind::WeChat => self.auto_start_wechat,
            AppKind::Qq => self.auto_start_qq,
            AppKind::ChatGpt => self.auto_start_chatgpt,
        }
    }

    pub fn toggle_auto_start(&mut self, app: AppKind) {
        let flag = match app {
            AppKind::WeChat => &mut self.auto_start_wechat,
            AppKind::Qq => &mut self.auto_start_qq,
            AppKind::ChatGpt => &mut self.auto_start_chatgpt,
        };
        *flag = !*flag;
    }

    pub fn startup_apps(&self) -> impl Iterator<Item = AppKind> + '_ {
        SUPPORTED_APPS.into_iter().filter(|app| self.auto_start(*app))
    }
}

/// Native ChatGPT launch must pass both gates, even on manual launch.
/// A pending request must be polled asynchronously; it must not block the host UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchDecision {
    AttachExisting,
    LaunchClash,
    WaitForNetwork,
    LaunchNative,
}

pub fn launch_decision(
    app: AppKind,
    native_window_exists: bool,
    clash_running: bool,
    chatgpt_reachable: bool,
) -> LaunchDecision {
    if app == AppKind::ChatGpt {
        if !clash_running {
            return LaunchDecision::LaunchClash;
        }
        if !chatgpt_reachable {
            return LaunchDecision::WaitForNetwork;
        }
    }
    if native_window_exists {
        LaunchDecision::AttachExisting
    } else {
        LaunchDecision::LaunchNative
    }
}

/// Pixel geometry of the *current* content area (after the sidebar).
/// Call again after resize, DPI change or sidebar toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

pub fn horizontal_split(area: Area, percent: u8, gap: i32, min_width: i32) -> Option<[Area; 2]> {
    let gap = gap.max(0);
    let min_width = min_width.max(1);
    let usable = area.width.checked_sub(gap)?;
    if area.height <= 0 || usable < min_width.checked_mul(2)? {
        return None;
    }
    let left = ((i64::from(usable) * i64::from(percent.clamp(10, 90))) / 100) as i32;
    let left = left.clamp(min_width, usable - min_width);
    Some([
        Area { width: left, ..area },
        Area { x: area.x.checked_add(left)?.checked_add(gap)?, width: usable - left, ..area },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_three_apps_are_supported_and_defaults_are_opt_in() {
        let settings = WorkspaceSettings::default();
        assert_eq!(SUPPORTED_APPS.map(AppKind::label), ["微信", "QQ", "ChatGPT"]);
        assert_eq!(settings.startup_apps().count(), 0);
    }

    #[test]
    fn auto_start_flags_are_independent_and_persisted() {
        for mask in 0..8 {
            let settings = WorkspaceSettings {
                auto_start_wechat: mask & 1 != 0,
                auto_start_qq: mask & 2 != 0,
                auto_start_chatgpt: mask & 4 != 0,
                ..Default::default()
            };
            let restored: WorkspaceSettings =
                serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
            let expected: Vec<_> = SUPPORTED_APPS.into_iter().enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0).map(|(_, app)| app).collect();
            assert_eq!(restored.startup_apps().collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn chatgpt_requires_clash_and_connectivity() {
        use LaunchDecision::*;
        assert_eq!(launch_decision(AppKind::ChatGpt, false, false, true), LaunchClash);
        assert_eq!(launch_decision(AppKind::ChatGpt, false, true, false), WaitForNetwork);
        assert_eq!(launch_decision(AppKind::ChatGpt, false, true, true), LaunchNative);
        assert_eq!(launch_decision(AppKind::ChatGpt, true, true, true), AttachExisting);
        assert_eq!(launch_decision(AppKind::WeChat, false, false, false), LaunchNative);
        assert_eq!(launch_decision(AppKind::Qq, true, false, false), AttachExisting);
    }

    #[test]
    fn split_reflows_with_content_area() {
        let area = Area { x: 240, y: 0, width: 1200, height: 800 };
        let [left, right] = horizontal_split(area, 50, 8, 300).unwrap();
        assert_eq!((left.width, right.width, right.x), (596, 596, 844));
        let expanded = Area { x: 0, width: 1440, ..area };
        let [left, right] = horizontal_split(expanded, 50, 8, 300).unwrap();
        assert_eq!((left.width, right.width, right.x), (716, 716, 724));
        assert!(horizontal_split(Area { width: 600, ..area }, 50, 8, 300).is_none());
    }
}
