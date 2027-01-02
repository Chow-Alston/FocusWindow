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

// Stable package families, including the registered OpenAI publisher ID.
pub fn chatgpt_family_priority(family: &str) -> Option<u8> {
    match family.to_ascii_lowercase().as_str() {
        "openai.codex_2p2nqsd0c76g0" => Some(0),
        "openai.chatgpt-desktop_2p2nqsd0c76g0" => Some(1),
        "openai.chatgpt_2p2nqsd0c76g0" => Some(2),
        _ => None,
    }
}

pub fn select_chatgpt_aumid(ids: &str) -> Option<&str> {
    ids.lines().map(str::trim).filter_map(|id| {
        let (family, app) = id.split_once('!')?;
        if app.is_empty() { return None; }
        let priority = chatgpt_family_priority(family)?;
        Some(((priority, !app.eq_ignore_ascii_case("App")), id))
    }).min_by_key(|(rank, _)| *rank).map(|(_, id)| id)
}

impl AppKind {
    pub fn client_kind(self) -> crate::client::Kind {
        match self {
            Self::WeChat => crate::client::Kind::WeChat,
            Self::Qq => crate::client::Kind::Qq,
            Self::ChatGpt => crate::client::Kind::ChatGpt,
        }
    }
    pub fn from_client_kind(kind: crate::client::Kind) -> Self {
        match kind {
            crate::client::Kind::WeChat => Self::WeChat,
            crate::client::Kind::Qq => Self::Qq,
            crate::client::Kind::ChatGpt => Self::ChatGpt,
        }
    }
    pub fn index(self) -> usize {
        match self { Self::WeChat => 0, Self::Qq => 1, Self::ChatGpt => 2 }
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
    pub split_apps: Option<[AppKind; 2]>,
    pub wechat_path: Option<String>,
    pub qq_path: Option<String>,
    pub qq_data_root: Option<String>,
    pub wechat_data_root: Option<String>,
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
            split_apps: None,
            wechat_path: None,
            qq_path: None,
            qq_data_root: None,
            wechat_data_root: None,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppState {
    #[default]
    Offline,
    Existing,
    Starting,
    WaitingNetwork,
    Recovering,
    Login,
    Running,
    Error,
}

impl AppState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Offline => "未启动",
            Self::Existing => "待接入",
            Self::Starting => "启动中",
            Self::WaitingNetwork => "等待网络",
            Self::Recovering => "运行中 · 等待窗口",
            Self::Login => "等待登录",
            Self::Running => "运行中",
            Self::Error => "异常 · 点击重试",
        }
    }
}

/// Clicking an already visible app changes focus, not its position.
/// A third app replaces the focused pane and preserves the other pane.
pub fn replace_focused_pane(mut pair: [AppKind; 2], focused: AppKind, target: AppKind) -> [AppKind; 2] {
    if pair.contains(&target) { return pair; }
    if let Some(i) = pair.iter().position(|kind| *kind == focused) { pair[i] = target; }
    pair
}

pub fn ratio_from_position(left: i32, width: i32, gap: i32, x: i32) -> u8 {
    let usable = width.saturating_sub(gap.max(0)).max(1);
    ((i64::from(x.saturating_sub(left)) * 100 / i64::from(usable)).clamp(10, 90)) as u8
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

/// A temporary focus override uses the same extremes as the manual divider.
pub fn effective_split_percent(saved:u8, focused_qq_side:Option<usize>)->u8 {
    match focused_qq_side {Some(0)=>90,Some(1)=>10,_=>saved}
}

#[test]
fn workspace_qq_focus_split_is_temporary_and_side_aware() {
    let area=Area{x:88,y:0,width:1600,height:760};
    for saved in [10,37,50,63,90] {
        let base=horizontal_split(area,saved,8,360).unwrap();
        let left=horizontal_split(area,effective_split_percent(saved,Some(0)),8,360).unwrap();
        let right=horizontal_split(area,effective_split_percent(saved,Some(1)),8,360).unwrap();
        assert_eq!(left[1].width,360);
        assert_eq!(right[0].width,360);
        assert_eq!(left[0].width,right[1].width);
        assert_eq!(horizontal_split(area,effective_split_percent(saved,None),8,360).unwrap(),base);
        assert_eq!(left[0].x+left[0].width+8,left[1].x);
        assert_eq!(right[0].x+right[0].width+8,right[1].x);
    }
}

/// QQ keeps priority against ChatGPT, independent of keyboard focus.
pub fn qq_chatgpt_side(kinds:[AppKind;2])->Option<usize> {
    match kinds {
        [AppKind::Qq,AppKind::ChatGpt]=>Some(0),
        [AppKind::ChatGpt,AppKind::Qq]=>Some(1),
        _=>None,
    }
}
pub fn priority_split(area:Area,qq_side:usize,gap:i32,min_width:i32)->Option<[Area;2]> {
    let gap=gap.max(0);
    let min=min_width.max(1);
    let usable=area.width.checked_sub(gap)?;
    if area.height<=0 || usable<min.checked_mul(2)? {return None;}
    let left=if qq_side==0 {usable-min}else{min};
    Some([Area{width:left,..area},Area{x:area.x.checked_add(left)?.checked_add(gap)?,width:usable-left,..area}])
}
/// One shared divider for the 1 -> 2 transition; a zero-width pane is hidden.
pub fn priority_split_entry(area:Area,qq_side:usize,enter_left:bool,gap:i32,min_width:i32,t:f32)->[Area;2] {
    let t=t.clamp(0.0,1.0);
    let width=area.width.max(0);
    let final_gap=gap.max(0).min(width);
    let available=width-final_gap;
    let min=min_width.max(0).min(available/2);
    let target=if qq_side==0 {available-min}else{min};
    let start=if enter_left {0}else{width};
    let gap=(final_gap as f32*t).round() as i32;
    let left=(start as f32+(target-start) as f32*t).round() as i32;
    let left=left.clamp(0,width-gap);
    [Area{width:left,..area},Area{x:area.x+left+gap,width:width-left-gap,..area}]
}
#[test]
fn workspace_qq_chatgpt_priority_follows_side_and_entry() {
    assert_eq!(qq_chatgpt_side([AppKind::Qq,AppKind::ChatGpt]),Some(0));
    assert_eq!(qq_chatgpt_side([AppKind::ChatGpt,AppKind::Qq]),Some(1));
    assert_eq!(qq_chatgpt_side([AppKind::Qq,AppKind::Qq]),None);
    for width in [728,1400,4200,7800] {
        let area=Area{x:88,y:0,width,height:760};
        for side in [0,1] {
            let target=priority_split(area,side,8,360).unwrap();
            assert_eq!(target[1-side].width,360);
            assert_eq!(target[side].width,width-368);
            for enter_left in [false,true] {
                let first=priority_split_entry(area,side,enter_left,8,360,0.0);
                assert_eq!(first[if enter_left{0}else{1}].width,0);
                let mut previous=first[0].width;
                for i in 0..=100 {
                    let [a,b]=priority_split_entry(area,side,enter_left,8,360,i as f32/100.0);
                    let gap=b.x-a.x-a.width;
                    assert!((0..=8).contains(&gap));
                    assert_eq!(a.width+b.width+gap,width);
                    assert!(if enter_left {a.width>=previous}else{a.width<=previous});
                    previous=a.width;
                }
                assert_eq!(priority_split_entry(area,side,enter_left,8,360,1.0),target);
            }
        }
    }
}

// A visible, responsive native shell is not necessarily a loaded application.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct AttachSample {
    pub renderer:usize,
    pub width:i32,
    pub height:i32,
    pub strong:bool,
}
pub struct AttachGate {
    first:std::time::Instant,
    stable:Option<(AttachSample,std::time::Instant)>,
    last:std::time::Instant,
}
impl AttachGate {
    pub fn new(now:std::time::Instant)->Self {Self{first:now,stable:None,last:now}}
    pub fn observe(&mut self,now:std::time::Instant,sample:Option<AttachSample>)->bool {
        use std::time::Duration;
        if now.saturating_duration_since(self.last)>Duration::from_secs(5){self.first=now;self.stable=None;}
        self.last=now;
        let Some(sample)=sample else{self.stable=None;return false;};
        let since=match self.stable {
            Some((old,since)) if old==sample=>since,
            _=>{self.stable=Some((sample,now));now}
        };
        let minimum=if sample.strong{5}else{10};
        now.saturating_duration_since(self.first)>=Duration::from_secs(minimum)
            && now.saturating_duration_since(since)>=Duration::from_secs(2)
    }
}
#[test]
fn workspace_attach_waits_for_stable_native_renderer() {
    use std::time::{Duration,Instant};
    let start=Instant::now();
    let at=|s|start+Duration::from_secs(s);
    let strong=AttachSample{renderer:7,width:800,height:600,strong:true};
    let mut gate=AttachGate::new(start);
    assert!(!gate.observe(at(0),None));
    assert!(!gate.observe(at(3),Some(strong)));
    assert!(!gate.observe(at(4),Some(strong)));
    assert!(gate.observe(at(5),Some(strong)));
    let changed=AttachSample{renderer:8,..strong};
    assert!(!gate.observe(at(6),Some(changed)));
    assert!(!gate.observe(at(7),None));
    assert!(!gate.observe(at(8),Some(changed)));
    assert!(gate.observe(at(10),Some(changed)));
    let mut fallback=AttachGate::new(start);
    let weak=AttachSample{strong:false,renderer:0,..strong};
    for s in 0..10 {assert!(!fallback.observe(at(s),Some(weak)));}
    assert!(fallback.observe(at(10),Some(weak)));
    assert!(!fallback.observe(at(30),Some(weak)));
}

pub const FOCUS_DIVIDER_MS:u64=260;
pub fn focus_divider_frame(from:u8,to:u8,elapsed_ms:f32)->u8 {
    let t=(elapsed_ms/FOCUS_DIVIDER_MS as f32).clamp(0.0,1.0);
    let t=t*t*(3.0-2.0*t);
    (from as f32+(to as f32-from as f32)*t).round() as u8
}

#[test]
fn workspace_focus_divider_motion_is_monotone_and_reversible() {
    let area=Area{x:88,y:0,width:1500,height:760};
    let mut prev=10;
    for ms in 0..=FOCUS_DIVIDER_MS {
        let p=focus_divider_frame(10,90,ms as f32);
        assert!(p>=prev);
        assert!((p as i32-focus_divider_frame(90,10,(FOCUS_DIVIDER_MS-ms) as f32) as i32).abs()<=1);
        let [l,r]=horizontal_split(area,p,8,360).unwrap();
        assert_eq!(r.x-l.x-l.width,8);
        assert_eq!(r.x+r.width,area.x+area.width);
        assert!(l.width>=360&&r.width>=360);
        prev=p;
    }
    assert_eq!(prev,90);
    assert_eq!(focus_divider_frame(90,37,260.0),37);
    let current=focus_divider_frame(10,90,100.0);
    assert_eq!(focus_divider_frame(current,10,0.0),current);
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
    fn official_chatgpt_identity_supports_unified_and_classic() {
        let ids = "OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0!App\ncom.openai.codex\nOpenAI.Codex_2p2nqsd0c76g0!App";
        assert_eq!(select_chatgpt_aumid(ids), Some("OpenAI.Codex_2p2nqsd0c76g0!App"));
        assert_eq!(select_chatgpt_aumid("OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0!App"), Some("OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0!App"));
        assert_eq!(select_chatgpt_aumid("OpenAI.Codex_fakepublisher!App\ncom.openai.codex"), None);
    }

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
    fn split_focus_keeps_panes_and_third_app_replaces_focused_side() {
        use AppKind::*;
        assert_eq!(replace_focused_pane([WeChat, Qq], WeChat, Qq), [WeChat, Qq]);
        assert_eq!(replace_focused_pane([WeChat, Qq], Qq, ChatGpt), [WeChat, ChatGpt]);
        assert_eq!(replace_focused_pane([WeChat, Qq], WeChat, ChatGpt), [ChatGpt, Qq]);
        assert_eq!(ratio_from_position(200, 1208, 8, 800), 50);
        assert_eq!(ratio_from_position(200, 1208, 8, 0), 10);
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

/// Smaller priority means higher visual weight. QQ prefixes are preferences, not identities.
pub fn account_priority(kind: AppKind, number: Option<&str>) -> u8 {
    match kind {
        AppKind::WeChat => 0,
        AppKind::Qq if number.is_some_and(|n| n.starts_with("22344")) => 1,
        AppKind::Qq if number.is_some_and(|n| n.starts_with("36315")) => 2,
        AppKind::Qq => 3,
        AppKind::ChatGpt => 4,
    }
}
pub fn weighted_pair(first: (u64,u8), second: (u64,u8)) -> [u64;2] {
    if first.1 <= second.1 { [first.0,second.0] } else { [second.0,first.0] }
}
#[test]
fn workspace_weighted_pairs_include_two_qq_accounts() {
    assert!(account_priority(AppKind::WeChat,None) < account_priority(AppKind::Qq,Some("223441234")));
    assert!(account_priority(AppKind::Qq,Some("223441234")) < account_priority(AppKind::Qq,Some("363151234")));
    assert_eq!(weighted_pair((1,4),(2,0)),[2,1]);
    assert_eq!(weighted_pair((1,2),(2,1)),[2,1]);
    assert_eq!(weighted_pair((1,0),(2,0)),[1,2]);
}

/// Rectangular pane motion uses smoothstep timing but no curved mesh distortion.
pub fn transition_progress(elapsed_ms: f32, duration_ms: f32) -> f32 {
    let t=(elapsed_ms/duration_ms.max(1.0)).clamp(0.0,1.0);
    t*t*(3.0-2.0*t)
}
pub fn lerp_area(a: Area,b: Area,t:f32) -> Area {
    let t=t.clamp(0.0,1.0);
    let lerp=|a:i32,b:i32| (a as f32+(b-a) as f32*t).round() as i32;
    Area{x:lerp(a.x,b.x),y:lerp(a.y,b.y),width:lerp(a.width,b.width).max(1),height:lerp(a.height,b.height).max(1)}
}
#[test]
fn workspace_rectangular_motion_endpoints() {
    let a=Area{x:80,y:200,width:40,height:40};
    let b=Area{x:80,y:0,width:800,height:720};
    assert_eq!(lerp_area(a,b,0.0),a);
    assert_eq!(lerp_area(a,b,1.0),b);
    assert_eq!(lerp_area(a,b,0.5),Area{x:80,y:100,width:420,height:380});
    assert_eq!(transition_progress(120.0,240.0),0.5);
    assert_eq!(transition_progress(300.0,240.0),1.0);
}

/// Compute a fixed-size native pane and its visible rectangle. Zero-width
/// endpoints represent a window fully outside the workspace, not a 1px HWND.
pub fn slide_frame(from: Area, to: Area, t: f32, workspace: Area, align_right: bool) -> (Area, Area) {
    let t = t.clamp(0.0, 1.0);
    let lerp = |a:i32,b:i32| (a as f32+(b-a) as f32*t).round() as i32;
    let left = lerp(from.x, to.x);
    let right = lerp(from.x+from.width, to.x+to.width);
    let top = lerp(from.y, to.y);
    let bottom = lerp(from.y+from.height, to.y+to.height);
    let width = from.width.max(to.width).max(1);
    let height = from.height.max(to.height).max(1);
    let pane = Area { x: if align_right { right-width } else { left }, y:top,width,height };
    let x = left.max(workspace.x).max(pane.x);
    let y = top.max(workspace.y).max(pane.y);
    let r = right.min(workspace.x+workspace.width).min(pane.x+pane.width);
    let b = bottom.min(workspace.y+workspace.height).min(pane.y+pane.height);
    let clip = Area { x:(x-pane.x).clamp(0,width),y:(y-pane.y).clamp(0,height),
        width:(r-x).max(0),height:(b-y).max(0) };
    (pane,clip)
}

#[test]
fn workspace_slide_clips_native_windows_at_moving_rail() {
    let from=Area{x:216,y:0,width:0,height:760};
    let to=Area{x:88,y:0,width:650,height:760};
    for i in 0..=10 {
        let t=i as f32/10.0;
        let rail=(216.0-128.0*t).round() as i32;
        let work=Area{x:rail,y:0,width:1400-rail,height:760};
        let (pane,clip)=slide_frame(from,to,t,work,true);
        assert_eq!(pane.width,650);
        assert_eq!(pane.height,760);
        assert_eq!(pane.x+clip.x,rail);
        assert!(pane.x+clip.x+clip.width<=1400);
        let (back,back_clip)=slide_frame(to,from,1.0-t,work,true);
        assert_eq!((pane,clip),(back,back_clip));
    }
    let (pane,clip)=slide_frame(from,to,0.0,Area{x:216,y:0,width:1184,height:760},true);
    assert_eq!(clip.width,0);
    assert_eq!(pane.x+pane.width,216);
    let (pane,clip)=slide_frame(from,to,1.0,Area{x:88,y:0,width:1312,height:760},true);
    assert_eq!(pane,to);
    assert_eq!(clip.width,650);
    let old=Area{x:216,y:0,width:1184,height:760};
    let retained=Area{x:746,y:0,width:654,height:760};
    let (left,lc)=slide_frame(from,to,0.5,Area{x:152,y:0,width:1248,height:760},true);
    let (right,rc)=slide_frame(old,retained,0.5,Area{x:152,y:0,width:1248,height:760},false);
    assert!(left.x+lc.x+lc.width <= right.x+rc.x);
    assert_eq!(right.width,old.width);
    let right_from=Area{x:1400,y:0,width:0,height:760};
    let (right,rc)=slide_frame(right_from,retained,0.5,Area{x:152,y:0,width:1248,height:760},false);
    assert_eq!(right.width,654);
    assert_eq!(right.x+rc.x+rc.width,1400);
}

/// Clamp the real native host pane to the workspace. A GPU-composited
/// child can paint outside an HWND region on some drivers; never put the
/// underlying pane behind the rail or beyond the right edge.
pub fn bounded_slide_frame(from: Area,to: Area,t:f32,work: Area,align_right:bool)->(Area,Area) {
    let (original,mask)=slide_frame(from,to,t,work,align_right);
    let width=original.width.min(work.width.max(1));
    let height=original.height.min(work.height.max(1));
    let x=original.x.clamp(work.x,work.x+(work.width-width).max(0));
    let y=original.y.clamp(work.y,work.y+(work.height-height).max(0));
    let pane=Area{x,y,width,height};
    let l=(original.x+mask.x).max(x);
    let top=(original.y+mask.y).max(y);
    let r=(original.x+mask.x+mask.width).min(x+width);
    let b=(original.y+mask.y+mask.height).min(y+height);
    (pane,Area{x:(l-x).clamp(0,width),y:(top-y).clamp(0,height),
        width:(r-l).max(0),height:(b-top).max(0)})
}

/// The vacant page remains visible to the right of the same native reveal
/// region. A zero-width first frame must preserve the whole page.
pub fn vacant_reveal_edge(from:Area,to:Area,t:f32,work:Area,align_right:bool)->i32 {
    let (pane,clip)=bounded_slide_frame(from,to,t,work,align_right);
    if clip.width==0 {work.x}
    else {(pane.x+clip.x+clip.width).clamp(work.x,work.x+work.width.max(0))}
}

#[test]
fn workspace_vacant_page_is_covered_by_single_entry_without_blank_frame() {
    for (side,width) in [(216,1184),(88,1312),(324,1776),(216,1)] {
        let work=Area{x:side,y:0,width,height:760};
        let from=Area{width:0,..work};
        let mut previous=work.x;
        for i in 0..=100 {
            let t=i as f32/100.0;
            let edge=vacant_reveal_edge(from,work,t,work,true);
            let (_,clip)=bounded_slide_frame(from,work,t,work,true);
            assert!(edge>=previous && edge<=work.x+work.width);
            assert_eq!(edge-work.x,clip.width);
            assert_eq!((edge-work.x)+(work.x+work.width-edge),work.width);
            previous=edge;
        }
        assert_eq!(vacant_reveal_edge(from,work,0.0,work,true),work.x);
        assert_eq!(vacant_reveal_edge(from,work,1.0,work,true),work.x+work.width);
    }
}

#[test]
fn workspace_slide_native_panes_never_cross_rail() {
    let old=Area{x:216,y:0,width:1184,height:760};
    let left=Area{x:88,y:0,width:650,height:760};
    let right=Area{x:746,y:0,width:654,height:760};
    let left_start=Area{x:216,y:0,width:0,height:760};
    let right_start=Area{x:1400,y:0,width:0,height:760};
    for i in 0..=100 {
        let t=i as f32/100.0;
        let x=(216.0-128.0*t).round() as i32;
        let work=Area{x,y:0,width:1400-x,height:760};
        for (a,b,align) in [(left_start,left,true),(old,right,false),(right_start,right,false),(old,left,false)] {
            let (pane,mask)=bounded_slide_frame(a,b,t,work,align);
            assert!(pane.x>=work.x && pane.x+pane.width<=1400);
            assert!(mask.x>=0 && mask.x+mask.width<=pane.width);
            assert!(mask.y>=0 && mask.y+mask.height<=pane.height);
            let (reverse,rm)=bounded_slide_frame(b,a,1.0-t,work,align);
            for (a,b) in [(pane.x,reverse.x),(pane.y,reverse.y),(pane.width,reverse.width),(pane.height,reverse.height),(mask.x,rm.x),(mask.y,rm.y),(mask.width,rm.width),(mask.height,rm.height)] {
                assert!((a-b).abs()<=1,"pixel rounding differs by more than one");
            }
        }
    }
}

/// A single moving divider drives both native rectangles. The gap is
/// identical to split view except when it collapses at either endpoint.
pub fn push_pair_frame(work: Area, progress: f32, gap: i32) -> [Area; 2] {
    let width = work.width.max(0);
    let center = (width as f32 * progress.clamp(0.0, 1.0)).round() as i32;
    let gap = gap.max(0).min(center.saturating_mul(2)).min((width-center).saturating_mul(2));
    let left = center-gap/2;
    let right = left+gap;
    [Area { width: left, ..work }, Area { x: work.x+right, width: width-right, ..work }]
}

#[test]
fn workspace_push_pair_has_shared_nonoverlapping_divider() {
    for (width,gap) in [(1184,8),(1185,12),(400,16),(1,8)] {
        let work = Area{x:216,y:0,width,height:760};
        let mut last=0;
        let mut last_right=work.x;
        for step in 0..=100 {
            let t=step as f32/100.0;
            let [new,old]=push_pair_frame(work,t,gap);
            assert_eq!(new.x,work.x);
            assert_eq!(old.x+old.width,work.x+width);
            let actual=old.x-new.x-new.width;
            assert!((0..=gap).contains(&actual));
            assert_eq!(new.width+actual+old.width,width);
            assert!(new.width>=last && old.x>=last_right);
            if new.width>=gap && old.width>=gap { assert_eq!(actual,gap); }
            last=new.width; last_right=old.x;
        }
        let [new,old]=push_pair_frame(work,0.0,gap);
        assert_eq!(new.width,0);assert_eq!(old,work);
        let [new,old]=push_pair_frame(work,1.0,gap);
        assert_eq!(new,work);assert_eq!(old.width,0);
    }
}

pub const PANE_MOTION_MS: u64 = 300;
/// Reveal the live pane early, with no abrupt switch between the icon and application.
pub fn icon_morph_alpha(reveal: f32) -> u8 {
    let t=((reveal-0.12)/0.64).clamp(0.0,1.0);
    ((1.0-t*t*(3.0-2.0*t))*255.0).round() as u8
}
#[test]
fn workspace_icon_morph_is_continuous_and_reversible() {
    assert_eq!(icon_morph_alpha(0.0),255);
    assert_eq!(icon_morph_alpha(1.0),0);
    assert!((1..255).contains(&icon_morph_alpha(0.44)));
    let values:Vec<_>=(0..=100).map(|i| icon_morph_alpha(i as f32/100.0)).collect();
    assert!(values.windows(2).all(|w| w[0]>=w[1]));
}

impl AppKind {
    pub fn rail_key(self) -> &'static str {
        match self { Self::WeChat=>"app:wechat",Self::Qq=>"app:qq",Self::ChatGpt=>"app:chatgpt" }
    }
}
/// One shared ordered list, independent of whether its app is running.
pub fn rail_priority(saved:&[String],key:&str,platform:AppKind,primary:bool,weight:u8)->(usize,u8) {
    let rank=saved.iter().position(|k|k==key)
        .or_else(|| primary.then(|| saved.iter().position(|k| k==platform.rail_key())).flatten());
    (rank.unwrap_or(usize::MAX),weight)
}
/// Media windows use a fixed transient position before the QQ group.
pub fn media_rail_index(platforms:impl Iterator<Item=AppKind>)->usize {
    let mut after_wechat=0;
    for (i,app) in platforms.enumerate() {
        if app==AppKind::Qq {return i;}
        if app==AppKind::WeChat {after_wechat=i+1;}
    }
    after_wechat
}
#[test]
fn workspace_media_row_precedes_qq_without_reordering_accounts() {
    let mut rows=vec![AppKind::WeChat,AppKind::WeChat,AppKind::Qq,AppKind::Qq,AppKind::ChatGpt];
    let at=media_rail_index(rows.iter().copied());
    assert_eq!(at,2);
    rows.insert(at,AppKind::WeChat);
    assert_eq!(rows,[AppKind::WeChat,AppKind::WeChat,AppKind::WeChat,AppKind::Qq,AppKind::Qq,AppKind::ChatGpt]);
    assert_eq!(media_rail_index([AppKind::WeChat,AppKind::ChatGpt].into_iter()),1);
    assert_eq!(media_rail_index([AppKind::ChatGpt,AppKind::WeChat,AppKind::Qq].into_iter()),2);
}
pub fn move_rail_row<T>(rows:&mut Vec<T>,from:usize,to:usize)->bool {
    if from==to || from>=rows.len() || to>=rows.len() {return false;}
    let item=rows.remove(from);rows.insert(to,item);true
}
#[test]
fn workspace_dormant_and_running_rows_share_order() {
    let mut rows=vec!["app:wechat".to_owned(),"qq:uin:223441234".to_owned(),"app:chatgpt".to_owned()];
    assert!(move_rail_row(&mut rows,2,0));
    assert_eq!(rows[0],"app:chatgpt");
    assert!(rail_priority(&rows,"chatgpt:account:desktop",AppKind::ChatGpt,true,4)
        < rail_priority(&rows,"qq:uin:223441234",AppKind::Qq,true,1));
    assert!(rail_priority(&[],"app:wechat",AppKind::WeChat,true,0)
        < rail_priority(&[],"chatgpt:account:desktop",AppKind::ChatGpt,true,4));
}
