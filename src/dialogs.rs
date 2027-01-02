use super::*;
use client::Kind;
use ui::{
    apply_rounded_window, clamp_to_monitor, palette, rect, scale, Canvas, PopoverIcon, F_ACC,
    F_BTN, F_HEAD, F_MENU, F_SUB, F_SUB_C,
};

#[derive(Clone)]
pub struct ManageRow {
    pub id: u64,
    pub kind: Kind,
    pub name: String,
    pub pid: u32,
    pub embedded: bool,
    pub failed: Option<&'static str>,
}

#[derive(Clone)]
pub struct SettingsSnap {
    pub theme: usize,
    pub dark: bool,
    pub collapsed: bool,
    pub autostart: bool,
    pub auto_attach: bool,
    pub auto_check_update: bool,
    pub update_interval_minutes: u32,
    pub update_on_start: bool,
    pub update_all_apps: bool,
    pub workspace: workspace::WorkspaceSettings,
    pub current_version: String,
    pub update: updater::UpdateView,
    pub status: Option<String>,
}

pub enum SettingsAction {
    Refresh,
    SetTheme(usize),
    ToggleSidebar,
    ToggleAutostart,
    ToggleAutoAttach,
    ToggleAutoCheckUpdate,
    SetUpdatePreferences(u32,bool,bool),
    CheckAllUpdates,
    ToggleAppStartup(workspace::AppKind),
    ToggleSplit,
    CheckUpdate,
    StartUpdate,
    CancelUpdate,
    OpenReleasePage,
    GithubConnect,
    OpenManage,
    OpenShortcuts,
    RequestExit,
}

pub enum ManageAction {
    Refresh,
    OpenAdd,
    BackSettings,
    Attach(u64),
    Detach(u64),
    Locate(u64),
    AttachAll(Vec<u64>),
}

pub enum AddAction {
    Launch(Kind),
    Attach(u64),
    Locate(u64),
    Refresh,
}

// =========================================================================
// 1. 通用 400 DIP 显式二次确认弹窗（用于退出应用、开启自启、授权自启自动接入）
// =========================================================================
struct ConfirmState {
    dark: bool,
    title: String,
    body: String,
    confirm_label: String,
    danger: bool,
    hover: i32,
    accepted: bool,
    done: bool,
    canvas: Canvas,
}

fn confirm_hit(dx: f32, dy: f32) -> i32 {
    if (352.0..=384.0).contains(&dx) && (18.0..=50.0).contains(&dy) {
        1
    } else if (194.0..=278.0).contains(&dx) && (144.0..=182.0).contains(&dy) {
        2
    } else if (288.0..=376.0).contains(&dx) && (144.0..=182.0).contains(&dy) {
        3
    } else {
        0
    }
}

unsafe fn paint_confirm(w: HWND, dc: HDC, st: &mut ConfirmState) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let s = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
    let p = palette(st.dark);
    st.canvas.clear(p.paper);
    if !p.dark || p.high_contrast {
        st.canvas
            .stroke([0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)], 16.0, 1.0, p.divider);
    }
    st.canvas.text(&st.title, [24.0, 20.0, 316.0, 28.0], F_HEAD, p.ink);
    if st.hover == 1 {
        st.canvas.fill([352.0, 18.0, 32.0, 32.0], 16.0, p.hover);
    }
    st.canvas.text("×", [352.0, 17.0, 32.0, 32.0], F_BTN, p.minor);
    let mut y = 62.0;
    for line in st.body.lines() {
        st.canvas.text(line, [24.0, y, cw - 48.0, 22.0], F_SUB, p.minor);
        y += 22.0;
    }
    st.canvas.fill(
        [194.0, 144.0, 84.0, 38.0],
        19.0,
        if st.hover == 2 { p.hover } else { p.muted },
    );
    st.canvas.text("取消", [194.0, 144.0, 84.0, 38.0], F_BTN, p.ink);
    let ok_bg = if st.danger {
        if st.hover == 3 { 0xD93654 } else { p.badge }
    } else if st.hover == 3 {
        p.indicator
    } else {
        p.accent
    };
    let ok_fg = if st.danger { 0xFFFFFF } else { p.on_accent };
    st.canvas.fill([288.0, 144.0, 88.0, 38.0], 19.0, ok_bg);
    st.canvas
        .text(&st.confirm_label, [288.0, 144.0, 88.0, 38.0], F_BTN, ok_fg);
    st.canvas.finish(w);
}

unsafe extern "system" fn confirm_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    let ptr = GetWindowLongPtrW(w, GWLP_USERDATA) as *mut ConfirmState;
    if ptr.is_null() {
        return DefWindowProcW(w, m, wp, lp);
    }
    let st = &mut *ptr;
    match m {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut ps);
            paint_confirm(w, dc, st);
            EndPaint(w, &ps);
            return 0;
        }
        WM_PRINTCLIENT => {
            paint_confirm(w, wp as HDC, st);
            return 0;
        }
        WM_MOUSEMOVE => {
            let dpi = GetDpiForWindow(w).max(96) as f32;
            let hit = confirm_hit(
                (lp & 0xffff) as i16 as f32 * 96.0 / dpi,
                ((lp >> 16) as i16 as f32) * 96.0 / dpi,
            );
            if st.hover != hit {
                st.hover = hit;
                InvalidateRect(w, null(), 0);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let dpi = GetDpiForWindow(w).max(96) as f32;
            match confirm_hit(
                (lp & 0xffff) as i16 as f32 * 96.0 / dpi,
                ((lp >> 16) as i16 as f32) * 96.0 / dpi,
            ) {
                1 | 2 => {
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                3 => {
                    st.accepted = true;
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                _ => {}
            }
            return 0;
        }
        WM_COMMAND => match wp as u16 {
            x if x == IDOK as u16 => {
                st.accepted = true;
                st.done = true;
                PostMessageW(w, WM_NULL, 0, 0);
                return 0;
            }
            x if x == IDCANCEL as u16 => {
                st.done = true;
                PostMessageW(w, WM_NULL, 0, 0);
                return 0;
            }
            _ => {}
        },
        WM_KEYDOWN if wp as u16 == VK_RETURN => {
            st.accepted = true;
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
            return 0;
        }
        WM_KEYDOWN if wp as u16 == VK_ESCAPE => {
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
            return 0;
        }
        WM_CLOSE => {
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(w, m, wp, lp)
}

pub unsafe fn show_confirm(
    owner: HWND,
    dark: bool,
    title: &str,
    body: &str,
    confirm_label: &str,
    danger: bool,
) -> bool {
    let Ok(canvas) = Canvas::new() else { return false };
    let module = GetModuleHandleW(null());
    let cls = w!("FocusWindow.Confirm");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(confirm_proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(owner).max(96) as i32;
    let (dw, dh) = (scale(400, dpi), scale(206, dpi));
    let mut hr = RECT::default();
    GetWindowRect(owner, &mut hr);
    let (x, y) = clamp_to_monitor(
        (hr.left + hr.right - dw) / 2,
        (hr.top + hr.bottom - dh) / 2,
        dw,
        dh,
        POINT {
            x: (hr.left + hr.right) / 2,
            y: (hr.top + hr.bottom) / 2,
        },
    );
    let mut state = ConfirmState {
        dark,
        title: title.to_owned(),
        body: body.to_owned(),
        confirm_label: confirm_label.to_owned(),
        danger,
        hover: 0,
        accepted: false,
        done: false,
        canvas,
    };
    let dlg = CreateWindowExW(
        0,
        cls,
        wide(title).as_ptr(),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        dw,
        dh,
        owner,
        null_mut(),
        module,
        null(),
    );
    if dlg.is_null() {
        return false;
    }
    SetWindowLongPtrW(dlg, GWLP_USERDATA, (&mut state as *mut ConfirmState) as isize);
    apply_rounded_window(dlg, dark, palette(dark));
    let scrim = ui::Scrim::create(owner, dlg, dark);
    EnableWindow(owner, 0);
    scrim.show();
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(dlg);
    let mut msg = MSG::default();
    while !state.done && IsWindow(dlg) != 0 && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(owner, 1);
    if IsWindow(dlg) != 0 {
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        DestroyWindow(dlg);
    }
    drop(scrim);
    SetForegroundWindow(owner);
    state.accepted
}

// =========================================================================
// 2. 432 DIP 设置弹窗（对齐 orbit.html#settings，排除重置示例与模拟发送）
// =========================================================================
struct SettingsState<'a> {
    snap: SettingsSnap,
    scroll: f32,
    hover: i32,
    done: bool,
    next: Option<SettingsAction>,
    canvas: Canvas,
    scrim: ui::Scrim,
    on_action: &'a mut dyn FnMut(HWND, SettingsAction) -> SettingsSnap,
}

unsafe fn draw_switch(c: &Canvas, x: f32, y: f32, on: bool, p: ui::Palette) {
    let (tw, th) = (38.0, 23.0);
    c.fill([x, y, tw, th], th / 2.0, if on { p.accent } else if p.dark { 0x757575 } else { p.minor });
    let knob_x = if on { x + tw - 11.5 } else { x + 11.5 };
    let knob_rgb = if on {
        p.on_accent
    } else if p.dark {
        0xE4E4E4
    } else {
        p.paper
    };
    c.dot(knob_x, y + th / 2.0, 8.5, knob_rgb);
}

// hit codes:
// 1=close, 2=done, 3=exit, 10=system, 11=light, 12=dark,
// 20=toggle sidebar, 21=toggle autostart, 22=toggle auto_attach, 23=toggle auto_check_update,
// 30=manage windows, 31=shortcuts,
// 40=check update, 41=start/retry download, 42=cancel download, 43=open release page
fn settings_hit(update: &updater::UpdateView, dx: f32, dy: f32) -> i32 {
    if (380.0..=412.0).contains(&dx) && (18.0..=50.0).contains(&dy) {
        return 1;
    }
    if (86.0..=152.0).contains(&dy) {
        if (24.0..=146.0).contains(&dx) {
            return 10;
        }
        if (154.0..=276.0).contains(&dx) {
            return 11;
        }
        if (284.0..=408.0).contains(&dx) {
            return 12;
        }
    }
    if (168.0..=226.0).contains(&dy) && (24.0..=408.0).contains(&dx) {
        return 20;
    }
    if (226.0..=284.0).contains(&dy) && (24.0..=408.0).contains(&dx) {
        return 21;
    }
    if (284.0..=342.0).contains(&dy) && (24.0..=408.0).contains(&dx) {
        return 22;
    }
    if (342.0..=400.0).contains(&dy) && (24.0..=408.0).contains(&dx) {
        if (24.0..=310.0).contains(&dx) && (369.0..=398.0).contains(&dy) {return 24;}
        return 23;
    }
    if (24.0..=408.0).contains(&dx) && (400.0..528.0).contains(&dy) {
        return 50 + ((dy - 400.0) / 32.0) as i32;
    }
    let dy = if dy >= 528.0 { dy - 128.0 } else { dy };
    if (416.0..=444.0).contains(&dy) {
        match update {
            updater::UpdateView::Idle | updater::UpdateView::UpToDate => {
                if (312.0..=396.0).contains(&dx) {
                    return 40;
                }
            }
            updater::UpdateView::Available { .. } => {
                if (242.0..=298.0).contains(&dx) {
                    return 43;
                }
                if (304.0..=396.0).contains(&dx) {
                    return 41;
                }
            }
            updater::UpdateView::Downloading { .. } => {
                if (332.0..=396.0).contains(&dx) {
                    return 42;
                }
            }
            updater::UpdateView::Error {
                can_retry_download, ..
            } => {
                if (242.0..=298.0).contains(&dx) {
                    return 43;
                }
                if (308.0..=396.0).contains(&dx) {
                    return if *can_retry_download { 41 } else { 40 };
                }
            }
            updater::UpdateView::Checking | updater::UpdateView::Applying { .. } => {}
        }
    }
    if (498.0..=530.0).contains(&dy) {
        if (250.0..=408.0).contains(&dx) { return 32; }
        if (24.0..=112.0).contains(&dx) {
            return 30;
        }
        if (156.0..=236.0).contains(&dx) {
            return 31;
        }
    }
    if (564.0..=602.0).contains(&dy) {
        if (24.0..=110.0).contains(&dx) {
            return 3;
        }
        if (324.0..=408.0).contains(&dx) {
            return 2;
        }
    }
    0
}

const SETTINGS_HEIGHT:f32=750.0;
const SETTINGS_HEADER:f32=54.0;
const SETTINGS_FOOTER:f32=58.0;
fn settings_scroll_max(height:f32)->f32 {(SETTINGS_HEIGHT-height).max(0.0)}
fn settings_view_hit(update:&updater::UpdateView,dx:f32,dy:f32,height:f32,scroll:f32)->i32 {
    if dy<0.0||dy>height{return 0;}
    let logical=if dy<SETTINGS_HEADER {dy}
        else if dy>=height-SETTINGS_FOOTER {dy+SETTINGS_HEIGHT-height}
        else {dy+scroll.clamp(0.0,settings_scroll_max(height))};
    settings_hit(update,dx,logical)
}
fn fit_settings_rect(work:RECT,desired:(i32,i32),center:POINT)->RECT {
    let margin=8;
    let width=desired.0.min((work.right-work.left-2*margin).max(1));
    let height=desired.1.min((work.bottom-work.top-2*margin).max(1));
    let x=(center.x-width/2).clamp(work.left+margin,(work.right-margin-width).max(work.left+margin));
    let y=(center.y-height/2).clamp(work.top+margin,(work.bottom-margin-height).max(work.top+margin));
    RECT{left:x,top:y,right:x+width,bottom:y+height}
}
unsafe fn settings_monitor_rect(center:POINT,dpi:i32)->RECT {
    let mon=MonitorFromPoint(center,MONITOR_DEFAULTTONEAREST);
    let mut info=MONITORINFO{cbSize:size_of::<MONITORINFO>() as _,..Default::default()};
    let desired=(scale(432,dpi),scale(750,dpi));
    if GetMonitorInfoW(mon,&mut info)!=0 {fit_settings_rect(info.rcWork,desired,center)}
    else {RECT{left:center.x-desired.0/2,top:center.y-desired.1/2,right:center.x+(desired.0+1)/2,bottom:center.y+(desired.1+1)/2}}
}
unsafe fn settings_pointer_hit(w:HWND,st:&SettingsState<'_>,lp:isize)->i32{
    let dpi=GetDpiForWindow(w).max(96) as f32;
    let r=rect(w);
    settings_view_hit(&st.snap.update,(lp&0xffff) as i16 as f32*96.0/dpi,
        (lp>>16) as i16 as f32*96.0/dpi,r.bottom as f32*96.0/dpi,st.scroll)
}

unsafe fn paint_settings(w: HWND, dc: HDC, st: &mut SettingsState<'_>) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let s = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
    let p = palette(st.snap.dark);
    st.canvas.clear(p.paper);
    if !p.dark || p.high_contrast {
        st.canvas
            .stroke([0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)], 18.0, 1.0, p.divider);
    }
    st.canvas.text("设置", [24.0, 20.0, 240.0, 28.0], F_HEAD, p.ink);
    if st.hover == 1 {
        st.canvas.fill([380.0, 18.0, 32.0, 32.0], 16.0, p.hover);
    }
    st.canvas.text("×", [380.0, 17.0, 32.0, 32.0], F_BTN, p.minor);

    st.scroll=st.scroll.clamp(0.0,settings_scroll_max(ch));
    st.canvas.dialog_clip(0.0,SETTINGS_HEADER,cw,(ch-SETTINGS_FOOTER).max(SETTINGS_HEADER));
    st.canvas.dialog_offset(-st.scroll);
    st.canvas.text("颜色模式", [24.0, 58.0, 120.0, 22.0], F_MENU, p.ink);
    for (hit, x, label, icon, active) in [
        (
            10,
            24.0,
            "跟随系统",
            PopoverIcon::ThemeSystem,
            !matches!(st.snap.theme, desktop::LIGHT | desktop::DARK),
        ),
        (11, 154.0, "浅色", PopoverIcon::ThemeLight, st.snap.theme == desktop::LIGHT),
        (12, 284.0, "深色", PopoverIcon::ThemeDark, st.snap.theme == desktop::DARK),
    ] {
        let box_ = [x, 86.0, 122.0, 66.0];
        let bg = if active && p.dark {
            0x383C46
        } else if st.hover == hit {
            p.hover
        } else {
            p.muted
        };
        st.canvas.fill(box_, 16.0, bg);
        if active {
            st.canvas.stroke(
                [box_[0] + 0.75, box_[1] + 0.75, box_[2] - 1.5, box_[3] - 1.5],
                15.25,
                1.5,
                p.accent,
            );
        }
        let fg = if active { p.accent } else { p.ink };
        st.canvas.draw_menu_icon(icon, x + 61.0, 108.0, fg);
        st.canvas.text(label, [x + 4.0, 124.0, 114.0, 22.0], F_SUB_C, fg);
    }

    for (hit, y, title, desc, on) in [
        (20, 168.0, "展开账号侧栏", "显示备注、平台与窗口状态", !st.snap.collapsed),
        (21, 226.0, "开机自动启动", "登录 Windows 时在后台启动 Focus Window", st.snap.autostart),
        (
            22,
            284.0,
            "启动时自动接入候选窗口",
            "打开或开机自启时一次性接入已有微信和 QQ",
            st.snap.auto_attach,
        ),
        (
            23,
            342.0,
            "自动检查更新",
            "",
            st.snap.auto_check_update,
        ),
    ] {
        if st.hover == hit {
            st.canvas.fill([18.0, y + 3.0, cw - 36.0, 52.0], 12.0, p.hover);
        }
        st.canvas.text(title, [24.0, y + 8.0, 326.0, 22.0], F_MENU, p.ink);
        if hit==23 {
            st.canvas.fill([24.0,y+29.0,185.0,25.0],8.0,if st.hover==24 {p.hover}else{p.muted});
            let label=format!("更新频率与范围设置  ▾");
            st.canvas.text(&label,[32.0,y+29.0,169.0,25.0],F_SUB,p.ink);
        } else {st.canvas.text(desc, [24.0, y + 30.0, 326.0, 18.0], F_SUB, p.minor);}
        draw_switch(&st.canvas, cw - 24.0 - 38.0, y + 17.0, on, p);
        st.canvas.fill([24.0, y + 57.0, cw - 48.0, 1.0], 0.0, p.divider);
    }

    for (hit, y, title, on) in [
        (50, 400.0, "启动时打开微信", st.snap.workspace.auto_start_wechat),
        (51, 432.0, "启动时打开 QQ", st.snap.workspace.auto_start_qq),
        (52, 464.0, "启动时打开 ChatGPT", st.snap.workspace.auto_start_chatgpt),
        (53, 496.0, "左右分屏（两个应用）", st.snap.workspace.split),
    ] {
        if st.hover == hit { st.canvas.fill([18.0, y, cw - 36.0, 32.0], 8.0, p.hover); }
        st.canvas.text(title, [24.0, y, 326.0, 32.0], F_MENU, p.ink);
        draw_switch(&st.canvas, cw - 62.0, y + 4.0, on, p);
    }

    // 版本与原地更新区块
    let card = [24.0, 538.0, cw - 48.0, 78.0];
    st.canvas.fill(card, 14.0, p.muted);
    if !p.dark || p.high_contrast {
        st.canvas.stroke(
            [card[0] + 0.5, card[1] + 0.5, card[2] - 1.0, card[3] - 1.0],
            13.5,
            1.0,
            p.divider,
        );
    }
    let ver_title = format!("FocusWindow v{}", st.snap.current_version);
    st.canvas.text(&ver_title, [36.0, 547.0, 268.0, 22.0], F_MENU, p.ink);

    match &st.snap.update {
        updater::UpdateView::Idle => {
            st.canvas.fill(
                [312.0, 544.0, 84.0, 28.0],
                14.0,
                if st.hover == 40 { p.hover } else { p.paper },
            );
            st.canvas.text("检查更新", [312.0, 544.0, 84.0, 28.0], F_SUB_C, p.ink);
            st.canvas.text(
                "仅请求 GitHub Releases，不上传用户数据。",
                [36.0, 577.0, 360.0, 20.0],
                F_SUB,
                p.minor,
            );
        }
        updater::UpdateView::Checking => {
            st.canvas.text("检查中…", [312.0, 544.0, 84.0, 28.0], F_SUB_C, p.minor);
            st.canvas.text(
                "正在检查更新…",
                [36.0, 577.0, 360.0, 20.0],
                F_SUB,
                p.minor,
            );
        }
        updater::UpdateView::UpToDate => {
            st.canvas.fill(
                [312.0, 544.0, 84.0, 28.0],
                14.0,
                if st.hover == 40 { p.hover } else { p.paper },
            );
            st.canvas.text("检查更新", [312.0, 544.0, 84.0, 28.0], F_SUB_C, p.ink);
            st.canvas.text(
                "当前已是最新版本",
                [36.0, 577.0, 360.0, 20.0],
                F_SUB,
                p.accent,
            );
        }
        updater::UpdateView::Available { version, .. } => {
            if st.hover == 43 {
                st.canvas.fill([242.0, 544.0, 56.0, 28.0], 12.0, p.hover);
            }
            st.canvas.text("发布页", [242.0, 544.0, 56.0, 28.0], F_SUB_C, p.accent);
            st.canvas.fill(
                [304.0, 544.0, 92.0, 28.0],
                14.0,
                if st.hover == 41 { p.indicator } else { p.accent },
            );
            st.canvas
                .text("立即更新", [304.0, 544.0, 92.0, 28.0], F_SUB_C, p.on_accent);
            let msg = format!("发现新版本 v{version}，支持原地更新并自动恢复窗口");
            st.canvas.text(&msg, [36.0, 577.0, 360.0, 20.0], F_SUB, p.accent);
        }
        updater::UpdateView::Downloading {
            version,
            downloaded,
            total,
        } => {
            st.canvas.fill(
                [332.0, 544.0, 64.0, 28.0],
                14.0,
                if st.hover == 42 { p.hover } else { p.paper },
            );
            st.canvas.text("取消", [332.0, 544.0, 64.0, 28.0], F_SUB_C, p.ink);
            let d_mb = *downloaded as f64 / (1024.0 * 1024.0);
            let (msg, frac) = if *total > 0 {
                let t_mb = *total as f64 / (1024.0 * 1024.0);
                let ratio = (*downloaded as f32 / *total as f32).clamp(0.0, 1.0);
                let pct = (ratio * 100.0).round() as u32;
                (
                    format!("正在下载 v{version} · {pct}% ({d_mb:.1} / {t_mb:.1} MB)"),
                    ratio,
                )
            } else {
                (format!("正在下载 v{version} · {d_mb:.1} MB"), 0.25)
            };
            st.canvas.text(&msg, [36.0, 574.0, 360.0, 18.0], F_SUB, p.minor);
            st.canvas.fill([36.0, 599.0, 360.0, 6.0], 3.0, p.divider);
            let fill_w = (360.0 * frac).max(6.0).min(360.0);
            st.canvas.fill([36.0, 599.0, fill_w, 6.0], 3.0, p.accent);
        }
        updater::UpdateView::Applying { version } => {
            st.canvas.text("重启中…", [312.0, 544.0, 84.0, 28.0], F_SUB_C, p.accent);
            let msg = format!("v{version} 校验通过，正在安全恢复窗口并重启…");
            st.canvas.text(&msg, [36.0, 577.0, 360.0, 20.0], F_SUB, p.accent);
        }
        updater::UpdateView::Error { message, .. } => {
            if st.hover == 43 {
                st.canvas.fill([242.0, 544.0, 56.0, 28.0], 12.0, p.hover);
            }
            st.canvas.text("下载页", [242.0, 544.0, 56.0, 28.0], F_SUB_C, p.accent);
            st.canvas.fill(
                [308.0, 544.0, 88.0, 28.0],
                14.0,
                if st.hover == 40 || st.hover == 41 { p.hover } else { p.paper },
            );
            st.canvas.text("重试", [308.0, 544.0, 88.0, 28.0], F_SUB_C, p.ink);
            st.canvas.text(message, [36.0, 577.0, 360.0, 24.0], F_SUB, p.danger);
        }
    }

    for (hit, x, w_, label) in [(30, 24.0, 88.0, "窗口管理"), (31, 156.0, 80.0, "快捷键")] {
        if st.hover == hit {
            st.canvas.fill([x - 8.0, 626.0, w_ + 16.0, 32.0], 14.0, p.hover);
        }
        st.canvas.text(label, [x, 626.0, w_, 32.0], F_MENU, p.accent);
    }

    if st.hover == 32 { st.canvas.fill([250.0,626.0,158.0,32.0],14.0,p.hover); }
    st.canvas.text(updater::github_connect_button(), [254.0,626.0,154.0,32.0], F_SUB_C,p.accent);
    if let Some(msg) = &st.snap.status {
        st.canvas.text(msg, [24.0, 662.0, cw - 48.0, 20.0], F_SUB, p.danger);
    } else {
        st.canvas.text(
            &updater::github_connect_status(),
            [24.0, 662.0, cw - 48.0, 20.0],
            F_SUB,
            p.minor,
        );
    }

    st.canvas.dialog_offset(0.0);
    st.canvas.dialog_unclip();
    if settings_scroll_max(ch)>0.0 {
        let track=(ch-SETTINGS_HEADER-SETTINGS_FOOTER-8.0).max(1.0);
        let thumb=(track*track/(track+settings_scroll_max(ch))).max(18.0).min(track);
        let y=SETTINGS_HEADER+4.0+(track-thumb)*st.scroll/settings_scroll_max(ch);
        st.canvas.fill([cw-7.0,y,3.0,thumb],1.5,p.minor);
        st.canvas.fill([24.0,ch-SETTINGS_FOOTER,cw-48.0,1.0],0.0,p.divider);
    }
    st.canvas.dialog_offset(ch-SETTINGS_HEIGHT);
    if st.hover == 3 {
        st.canvas.fill([18.0, 692.0, 96.0, 38.0], 19.0, p.hover);
    }
    st.canvas.text("退出应用", [24.0, 692.0, 84.0, 38.0], F_MENU, p.danger);
    st.canvas.fill(
        [324.0, 692.0, 84.0, 38.0],
        19.0,
        if st.hover == 2 { p.indicator } else { p.accent },
    );
    st.canvas.text("完成", [324.0, 692.0, 84.0, 38.0], F_BTN, p.on_accent);
    st.canvas.dialog_offset(0.0);
    st.canvas.finish(w);
}

// Separate native modal keeps the editable combo boxes accessible by keyboard
// and avoids clipping them inside the scrollable custom settings canvas.
struct UpdatePreferencesDialog {
    boxes:[HWND;3],
    startup:HWND,
    all:HWND,
    result:Option<SettingsAction>,
    done:bool,
}
unsafe extern "system" fn update_preferences_proc(w:HWND,msg:u32,wp:usize,lp:isize)->isize {
    let p=GetWindowLongPtrW(w,GWLP_USERDATA) as *mut UpdatePreferencesDialog;
    if !p.is_null() {
        let s=&mut *p;
        match msg {
            WM_CLOSE=>{s.done=true;return 0;}
            WM_COMMAND=>{
                let id=wp&0xffff;
                let notice=(wp>>16)&0xffff;
                if (20..=22).contains(&id) && notice==CBN_EDITCHANGE as usize {
                    let i=id-20;
                    let h=s.boxes[i];
                    let max=[7,24,59][i];
                    let mut buf=vec![0u16;GetWindowTextLengthW(h).max(0) as usize+1];
                    let len=GetWindowTextW(h,buf.as_mut_ptr(),buf.len() as i32).max(0) as usize;
                    let raw=String::from_utf16_lossy(&buf[..len]);
                    let normalized=desktop::numeric_update_edit(&raw,max);
                    if normalized!=raw {
                        SetWindowTextW(h,wide(&normalized).as_ptr());
                        SendMessageW(h,CB_SETEDITSEL,0,(-1i32) as isize);
                    }
                    if !normalized.is_empty() && normalized.len()>=max.to_string().len() {
                        let next=if i<2{s.boxes[i+1]}else{s.startup};
                        SetFocus(next);
                        if i<2 {SendMessageW(next,CB_SETEDITSEL,0,0xffff0000u32 as isize);}
                    }
                    return 0;
                }
                match id {
                    1=>{
                        let mut nums=[0u32;3];
                        for (i,h) in s.boxes.iter().enumerate() {
                            let mut buf=[0u16;16];
                            let len=GetWindowTextW(*h,buf.as_mut_ptr(),buf.len() as i32);
                            let raw=String::from_utf16_lossy(&buf[..len.max(0) as usize]);
                            let Some(n)=raw.parse::<u32>().ok().filter(|_|!raw.is_empty() && raw.bytes().all(|b|b.is_ascii_digit())) else {
                                MessageBoxW(w,w!("请输入有效的整数。"),w!("更新设置"),MB_OK|MB_ICONWARNING);return 0;
                            };
                            nums[i]=n;
                        }
                        let Some(minutes)=desktop::update_interval_parts(nums[0],nums[1],nums[2]) else {
                            MessageBoxW(w,w!("天 0–7，小时 0–24，分钟 0–59；不能全部为 0。"),w!("更新设置"),MB_OK|MB_ICONWARNING);return 0;
                        };
                        let checked=|h|SendMessageW(h,BM_GETCHECK,0,0)==1;
                        s.result=Some(SettingsAction::SetUpdatePreferences(minutes,checked(s.startup),checked(s.all)));
                        s.done=true;return 0;
                    }
                    2=>{s.done=true;return 0;}
                    3=>{s.result=Some(SettingsAction::CheckUpdate);s.done=true;return 0;}
                    4=>{s.result=Some(SettingsAction::CheckAllUpdates);s.done=true;return 0;}
                    _=>{}
                }
            }
            _=>{}
        }
    }
    DefWindowProcW(w,msg,wp,lp)
}
unsafe fn update_preferences_dialog(owner:HWND,snap:&SettingsSnap)->Option<SettingsAction> {
    let instance=GetModuleHandleW(null());
    let class=w!("FocusWindow.UpdatePreferences");
    let wc=WNDCLASSW{hInstance:instance,lpfnWndProc:Some(update_preferences_proc),lpszClassName:class,hCursor:LoadCursorW(null_mut(),IDC_ARROW),hbrBackground:(COLOR_WINDOW+1) as _,..Default::default()};
    RegisterClassW(&wc);
    let dpi=GetDpiForWindow(owner).max(96) as i32;
    let sc=|n|scale(n,dpi);
    let mut r=RECT::default();GetWindowRect(owner,&mut r);
    let (dw,dh)=(sc(420),sc(350));
    let w=CreateWindowExW(WS_EX_DLGMODALFRAME,class,w!("自动更新检查设置"),WS_POPUP|WS_CAPTION|WS_SYSMENU,
        (r.left+r.right-dw)/2,(r.top+r.bottom-dh)/2,dw,dh,owner,null_mut(),instance,null());
    if w.is_null(){return None;}
    let control=|class:*const u16,label:&str,style:u32,x:i32,y:i32,width:i32,height:i32,id:usize|{
        let h=CreateWindowExW(0,class,wide(label).as_ptr(),WS_CHILD|WS_VISIBLE|style,sc(x),sc(y),sc(width),sc(height),w,id as _,instance,null());
        SendMessageW(h,WM_SETFONT,GetStockObject(DEFAULT_GUI_FONT as i32) as usize,1);h
    };
    control(w!("STATIC"),"每隔以下时间检查一次（至少 1 分钟）",0,18,16,365,24,0);
    let total=desktop::update_interval(snap.update_interval_minutes);
    let d=(total/1440).min(7);let h=(total-d*1440)/60;let m=total%60;
    let mut boxes=[null_mut();3];
    for (i,(label,max,value)) in [("天",7,d),("小时",24,h),("分钟",59,m)].into_iter().enumerate(){
        let x=18+i as i32*124;
        control(w!("STATIC"),label,0,x,43,105,20,0);
        let box_=control(w!("COMBOBOX"),"",WS_TABSTOP|CBS_DROPDOWN as u32|WS_VSCROLL,x,65,110,180,20+i);
        for v in 0..=max {SendMessageW(box_,CB_ADDSTRING,0,wide(&v.to_string()).as_ptr() as isize);}
        SetWindowTextW(box_,wide(&value.to_string()).as_ptr());
        let mut info=COMBOBOXINFO{cbSize:size_of::<COMBOBOXINFO>() as u32,..Default::default()};
        if GetComboBoxInfo(box_,&mut info)!=0 && !info.hwndItem.is_null(){
            let style=GetWindowLongW(info.hwndItem,GWL_STYLE);
            SetWindowLongW(info.hwndItem,GWL_STYLE,style|ES_NUMBER as i32);
        }
        boxes[i]=box_;
    }
    let startup=control(w!("BUTTON"),"启动时检查更新",WS_TABSTOP|BS_AUTOCHECKBOX as u32,18,106,360,24,30);
    SendMessageW(startup,BM_SETCHECK,snap.update_on_start as usize,0);
    control(w!("STATIC"),"自动检查范围（单选）",0,18,139,360,22,0);
    let own=control(w!("BUTTON"),"仅检查本应用",WS_TABSTOP|WS_GROUP|BS_AUTORADIOBUTTON as u32,18,162,360,24,31);
    let all=control(w!("BUTTON"),"检查全部 HYEA 应用",BS_AUTORADIOBUTTON as u32,18,188,360,24,32);
    SendMessageW(own,BM_SETCHECK,(!snap.update_all_apps) as usize,0);
    SendMessageW(all,BM_SETCHECK,snap.update_all_apps as usize,0);
    control(w!("BUTTON"),"手动检查本应用",WS_TABSTOP|WS_GROUP|BS_PUSHBUTTON as u32,18,224,174,29,3);
    control(w!("BUTTON"),"手动检查全部应用",WS_TABSTOP|BS_PUSHBUTTON as u32,202,224,174,29,4);
    control(w!("BUTTON"),"保存",WS_TABSTOP|BS_DEFPUSHBUTTON as u32,202,266,83,29,1);
    control(w!("BUTTON"),"取消",WS_TABSTOP|BS_PUSHBUTTON as u32,293,266,83,29,2);
    let mut state=UpdatePreferencesDialog{boxes,startup,all,result:None,done:false};
    SetWindowLongPtrW(w,GWLP_USERDATA,(&mut state as *mut UpdatePreferencesDialog) as isize);
    EnableWindow(owner,0);ShowWindow(w,SW_SHOW);SetFocus(boxes[0]);
    let mut msg=MSG::default();
    while !state.done && IsWindow(w)!=0 {
        let n=GetMessageW(&mut msg,w,0,0);
        if n<=0 {if n==0{PostQuitMessage(msg.wParam as i32);}break;}
        if IsDialogMessageW(w,&msg)==0 {TranslateMessage(&msg);DispatchMessageW(&msg);}
    }
    SetWindowLongPtrW(w,GWLP_USERDATA,0);DestroyWindow(w);EnableWindow(owner,1);SetForegroundWindow(owner);
    state.result
}

unsafe extern "system" fn settings_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    let ptr = GetWindowLongPtrW(w, GWLP_USERDATA) as *mut SettingsState<'static>;
    if ptr.is_null() {
        return DefWindowProcW(w, m, wp, lp);
    }
    let st = &mut *ptr;
    match m {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut ps);
            paint_settings(w, dc, st);
            EndPaint(w, &ps);
            return 0;
        }
        WM_PRINTCLIENT => {
            paint_settings(w, wp as HDC, st);
            return 0;
        }
        ui::DIALOG_REFRESH => {
            st.snap = (st.on_action)(w, SettingsAction::Refresh);
            apply_rounded_window(w, st.snap.dark, palette(st.snap.dark));
            st.scrim.set_dark(st.snap.dark);
            if matches!(st.snap.update, updater::UpdateView::Applying { .. }) {
                st.done = true;
                PostMessageW(w, WM_NULL, 0, 0);
            } else {
                InvalidateRect(w, null(), 0);
            }
            return 0;
        }
        WM_NCHITTEST => {
            let mut pt = POINT {
                x: (lp & 0xffff) as i16 as i32,
                y: ((lp >> 16) & 0xffff) as i16 as i32,
            };
            ScreenToClient(w, &mut pt);
            let dpi = GetDpiForWindow(w).max(96) as f32;
            let (dx, dy) = (pt.x as f32 * 96.0 / dpi, pt.y as f32 * 96.0 / dpi);
            if dy < 54.0 && settings_hit(&st.snap.update, dx, dy) == 0 {
                return HTCAPTION as isize;
            }
            return HTCLIENT as isize;
        }
        WM_MOUSEWHEEL => {
            let height=rect(w).bottom as f32*96.0/GetDpiForWindow(w).max(96) as f32;
            let delta=(wp>>16) as i16 as f32;
            st.scroll=(st.scroll-delta/120.0*56.0).clamp(0.0,settings_scroll_max(height));
            st.hover=0;
            InvalidateRect(w,null(),0);
            return 0;
        }
        WM_KEYDOWN if matches!(wp as u16,VK_PRIOR|VK_NEXT|VK_HOME|VK_END|VK_UP|VK_DOWN) => {
            let height=rect(w).bottom as f32*96.0/GetDpiForWindow(w).max(96) as f32;
            let max=settings_scroll_max(height);
            st.scroll=match wp as u16 {
                VK_HOME=>0.0,VK_END=>max,VK_PRIOR=>st.scroll-180.0,VK_NEXT=>st.scroll+180.0,
                VK_UP=>st.scroll-32.0,_=>st.scroll+32.0
            }.clamp(0.0,max);
            st.hover=0;InvalidateRect(w,null(),0);return 0;
        }
        WM_DPICHANGED => {
            let r=*(lp as *const RECT);
            let center=POINT{x:(r.left+r.right)/2,y:(r.top+r.bottom)/2};
            let fit=settings_monitor_rect(center,(wp&0xffff) as i32);
            SetWindowPos(w,null_mut(),fit.left,fit.top,fit.right-fit.left,fit.bottom-fit.top,SWP_NOZORDER|SWP_NOACTIVATE);
            InvalidateRect(w,null(),0);return 0;
        }
        WM_EXITSIZEMOVE => {
            let mut r=RECT::default();
            if GetWindowRect(w,&mut r)!=0{
                let center=POINT{x:(r.left+r.right)/2,y:(r.top+r.bottom)/2};
                let fit=settings_monitor_rect(center,GetDpiForWindow(w).max(96) as i32);
                SetWindowPos(w,null_mut(),fit.left,fit.top,fit.right-fit.left,fit.bottom-fit.top,SWP_NOZORDER|SWP_NOACTIVATE);
                InvalidateRect(w,null(),0);
            }
            return 0;
        }
        WM_MOUSEMOVE => {
            let hit = settings_pointer_hit(w,st,lp);
            if st.hover != hit {
                st.hover = hit;
                InvalidateRect(w, null(), 0);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            match settings_pointer_hit(w,st,lp) {
                1 | 2 => {
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                3 => {
                    st.next = Some(SettingsAction::RequestExit);
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                10 => {
                    st.snap = (st.on_action)(w, SettingsAction::SetTheme(desktop::SYSTEM));
                    apply_rounded_window(w, st.snap.dark, palette(st.snap.dark));
                    st.scrim.set_dark(st.snap.dark);
                    InvalidateRect(w, null(), 0);
                }
                11 => {
                    st.snap = (st.on_action)(w, SettingsAction::SetTheme(desktop::LIGHT));
                    apply_rounded_window(w, st.snap.dark, palette(st.snap.dark));
                    st.scrim.set_dark(st.snap.dark);
                    InvalidateRect(w, null(), 0);
                }
                12 => {
                    st.snap = (st.on_action)(w, SettingsAction::SetTheme(desktop::DARK));
                    apply_rounded_window(w, st.snap.dark, palette(st.snap.dark));
                    st.scrim.set_dark(st.snap.dark);
                    InvalidateRect(w, null(), 0);
                }
                20 => {
                    st.snap = (st.on_action)(w, SettingsAction::ToggleSidebar);
                    InvalidateRect(w, null(), 0);
                }
                21 => {
                    st.snap = (st.on_action)(w, SettingsAction::ToggleAutostart);
                    InvalidateRect(w, null(), 0);
                }
                22 => {
                    st.snap = (st.on_action)(w, SettingsAction::ToggleAutoAttach);
                    InvalidateRect(w, null(), 0);
                }
                23 => {
                    st.snap = (st.on_action)(w, SettingsAction::ToggleAutoCheckUpdate);
                    InvalidateRect(w, null(), 0);
                }
                24 => {
                    let snapshot=st.snap.clone();
                    if let Some(action)=update_preferences_dialog(w,&snapshot) {
                        st.snap=(st.on_action)(w,action);
                    }
                    InvalidateRect(w,null(),0);
                }
                50..=52 => {
                    let app = match settings_pointer_hit(w,st,lp) {
                        50 => workspace::AppKind::WeChat,
                        51 => workspace::AppKind::Qq,
                        _ => workspace::AppKind::ChatGpt,
                    };
                    st.snap = (st.on_action)(w, SettingsAction::ToggleAppStartup(app));
                    InvalidateRect(w, null(), 0);
                }
                53 => {
                    st.snap = (st.on_action)(w, SettingsAction::ToggleSplit);
                    InvalidateRect(w, null(), 0);
                }
                30 => {
                    st.next = Some(SettingsAction::OpenManage);
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                31 => {
                    st.next = Some(SettingsAction::OpenShortcuts);
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                32 => {
                    st.snap = (st.on_action)(w, SettingsAction::GithubConnect);
                    InvalidateRect(w, null(), 0);
                }
                40 => {
                    st.snap = (st.on_action)(w, SettingsAction::CheckUpdate);
                    InvalidateRect(w, null(), 0);
                }
                41 => {
                    st.snap = (st.on_action)(w, SettingsAction::StartUpdate);
                    InvalidateRect(w, null(), 0);
                }
                42 => {
                    st.snap = (st.on_action)(w, SettingsAction::CancelUpdate);
                    InvalidateRect(w, null(), 0);
                }
                43 => {
                    st.snap = (st.on_action)(w, SettingsAction::OpenReleasePage);
                    InvalidateRect(w, null(), 0);
                }
                _ => {}
            }
            return 0;
        }
        WM_KEYDOWN if wp as u16 == VK_ESCAPE => {
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
            return 0;
        }
        WM_CLOSE => {
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(w, m, wp, lp)
}

pub unsafe fn show_settings(
    host: HWND,
    init: SettingsSnap,
    on_hwnd: impl FnOnce(HWND),
    on_action: &mut dyn FnMut(HWND, SettingsAction) -> SettingsSnap,
) -> Option<SettingsAction> {
    let Ok(canvas) = Canvas::new() else { return None };
    let module = GetModuleHandleW(null());
    let cls = w!("FocusWindow.Settings");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(settings_proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let mut hr=RECT::default();
    GetWindowRect(host,&mut hr);
    let fit=settings_monitor_rect(POINT{x:(hr.left+hr.right)/2,y:(hr.top+hr.bottom)/2},dpi);
    let (x,y,dw,dh)=(fit.left,fit.top,fit.right-fit.left,fit.bottom-fit.top);
    let dark = init.dark;
    let mut state = SettingsState {
        snap: init,
        scroll: 0.0,
        hover: 0,
        done: false,
        next: None,
        canvas,
        scrim: ui::Scrim::none(),
        on_action,
    };
    let dlg = CreateWindowExW(
        0,
        cls,
        w!("设置"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        dw,
        dh,
        host,
        null_mut(),
        module,
        null(),
    );
    if dlg.is_null() {
        return None;
    }
    on_hwnd(dlg);
    SetWindowLongPtrW(dlg, GWLP_USERDATA, (&mut state as *mut SettingsState<'_>) as isize);
    apply_rounded_window(dlg, dark, palette(dark));
    state.scrim = ui::Scrim::create(host, dlg, dark);
    EnableWindow(host, 0);
    state.scrim.show();
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(dlg);
    let mut msg = MSG::default();
    while !state.done && IsWindow(dlg) != 0 && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(host, 1);
    if IsWindow(dlg) != 0 {
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        DestroyWindow(dlg);
    }
    state.scrim = ui::Scrim::none();
    SetForegroundWindow(host);
    state.next
}

unsafe fn sync_dialog_size(w: HWND, width_dip: i32, height_dip: i32) {
    let dpi = GetDpiForWindow(w).max(96) as i32;
    let (dw, dh) = (scale(width_dip, dpi), scale(height_dip, dpi));
    let mut wr = RECT::default();
    if GetWindowRect(w, &mut wr) == 0 {
        return;
    }
    if wr.right - wr.left == dw && wr.bottom - wr.top == dh {
        return;
    }
    let (x, y) = clamp_to_monitor(
        wr.left,
        wr.top,
        dw,
        dh,
        POINT {
            x: (wr.left + wr.right) / 2,
            y: (wr.top + wr.bottom) / 2,
        },
    );
    SetWindowPos(w, null_mut(), x, y, dw, dh, SWP_NOZORDER | SWP_NOACTIVATE);
}

// =========================================================================
// 3. 400 DIP 窗口管理弹窗（对齐 orbit.html#manage，含 PID、实时刷新与批量防重入）
// =========================================================================
struct ManageState<'a> {
    dark: bool,
    rows: Vec<ManageRow>,
    status: String,
    qq_classic_count: usize,
    scroll: f32,
    hover: i32,
    busy: bool,
    done: bool,
    next: Option<ManageAction>,
    canvas: Canvas,
    on_action: &'a mut dyn FnMut(ManageAction) -> (Vec<ManageRow>, String, usize),
}

pub(crate) fn manage_refresh_status(total: usize, qq_classic_count: usize) -> String {
    if qq_classic_count > 0 {
        format!("已刷新，共 {total} 个窗口（检测到 {qq_classic_count} 个 QQ 经典模式）")
    } else {
        format!("已刷新，共 {total} 个窗口")
    }
}

fn manage_extra(qq_classic_count: usize) -> f32 {
    if qq_classic_count > 0 { 62.0 } else { 0.0 }
}

fn manage_height_dip(qq_classic_count: usize) -> i32 {
    if qq_classic_count > 0 { 520 } else { 458 }
}

// hit codes:
// 1=close, 2=refresh, 3=add, 4=back settings, 5=primary (attach all / done)
// 100 + i*2 = row primary (detach/attach/retry), 100 + i*2 + 1 = row locate
fn manage_hit(st: &ManageState<'_>, dx: f32, dy: f32) -> i32 {
    if (352.0..=384.0).contains(&dx) && (18.0..=50.0).contains(&dy) {
        return 1;
    }
    if (88.0..=334.0).contains(&dy) {
        for (i, row) in st.rows.iter().enumerate() {
            let y = 88.0 + i as f32 * 60.0 - st.scroll;
            if dy >= y && dy < y + 60.0 {
                if (312.0..=376.0).contains(&dx) && (y + 12.0..=y + 46.0).contains(&dy) {
                    return 100 + (i as i32) * 2;
                }
                if !row.embedded && (246.0..=304.0).contains(&dx) && (y + 12.0..=y + 46.0).contains(&dy)
                {
                    return 100 + (i as i32) * 2 + 1;
                }
            }
        }
    }
    let extra = manage_extra(st.qq_classic_count);
    if (348.0 + extra..=378.0 + extra).contains(&dy) {
        if (24.0..=114.0).contains(&dx) {
            return 2;
        }
        if (300.0..=376.0).contains(&dx) {
            return 3;
        }
    }
    if (398.0 + extra..=436.0 + extra).contains(&dy) {
        if (154.0..=244.0).contains(&dx) {
            return 4;
        }
        if (254.0..=376.0).contains(&dx) {
            return 5;
        }
    }
    0
}

unsafe fn paint_manage(w: HWND, dc: HDC, st: &mut ManageState<'_>) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let s = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
    let p = palette(st.dark);
    st.canvas.clear(p.paper);
    if !p.dark || p.high_contrast {
        st.canvas
            .stroke([0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)], 18.0, 1.0, p.divider);
    }
    st.canvas.text("窗口管理", [24.0, 20.0, 280.0, 28.0], F_HEAD, p.ink);
    if st.hover == 1 {
        st.canvas.fill([352.0, 18.0, 32.0, 32.0], 16.0, p.hover);
    }
    st.canvas.text("×", [352.0, 17.0, 32.0, 32.0], F_BTN, p.minor);
    st.canvas.text(&st.status, [24.0, 56.0, cw - 48.0, 22.0], F_SUB, p.minor);

    if st.rows.is_empty() {
        st.canvas.text(
            "未发现微信或 QQ 窗口，点下方「刷新列表」或「添加账号」。",
            [24.0, 180.0, cw - 48.0, 28.0],
            F_SUB_C,
            p.minor,
        );
    } else {
        for (i, row) in st.rows.iter().enumerate() {
            let y = 88.0 + i as f32 * 60.0 - st.scroll;
            if y + 60.0 < 88.0 || y > 334.0 {
                continue;
            }
            st.canvas.draw_platform_badge(24.0, y + 15.0, 28.0, row.kind);
            let text_w = if row.embedded { 244.0 } else { 180.0 };
            st.canvas.text(&row.name, [62.0, y + 10.0, text_w, 22.0], F_ACC, p.ink);
            let state_str = if row.embedded {
                "已接入"
            } else if row.failed.is_some() {
                "接入失败"
            } else {
                "独立窗口"
            };
            let sub = format!("{} · {state_str} · PID {}", row.kind.label(), row.pid);
            st.canvas.text(
                &sub,
                [62.0, y + 32.0, text_w, 18.0],
                F_SUB,
                if row.failed.is_some() { p.danger } else { p.minor },
            );
            let pri_hit = 100 + (i as i32) * 2;
            let loc_hit = pri_hit + 1;
            if !row.embedded {
                st.canvas.fill(
                    [246.0, y + 13.0, 58.0, 32.0],
                    16.0,
                    if st.hover == loc_hit { p.hover } else { p.muted },
                );
                st.canvas.text("定位", [246.0, y + 13.0, 58.0, 32.0], F_SUB_C, p.ink);
            }
            let lbl = if row.embedded {
                "弹出"
            } else if row.failed.is_some() {
                "重试"
            } else {
                "接入"
            };
            st.canvas.fill(
                [312.0, y + 13.0, 64.0, 32.0],
                16.0,
                if st.hover == pri_hit { p.hover } else { p.muted },
            );
            st.canvas.text(lbl, [312.0, y + 13.0, 64.0, 32.0], F_SUB_C, p.ink);
            st.canvas.fill([24.0, y + 59.0, cw - 48.0, 1.0], 0.0, p.divider);
        }
    }

    // 底部遮挡带防止列表文字溢出覆盖底部提示条与动作栏
    st.canvas.fill([1.0, 336.0, cw - 2.0, ch - 337.0], 0.0, p.paper);
    let extra = manage_extra(st.qq_classic_count);
    if st.qq_classic_count > 0 {
        st.canvas
            .draw_qq_classic_banner([24.0, 344.0, cw - 48.0, 52.0], st.qq_classic_count, p);
    }
    if st.hover == 2 {
        st.canvas.fill([18.0, 348.0 + extra, 96.0, 30.0], 14.0, p.hover);
    }
    st.canvas.text("刷新列表", [24.0, 348.0 + extra, 84.0, 30.0], F_MENU, p.accent);
    if st.hover == 3 {
        st.canvas.fill([296.0, 348.0 + extra, 84.0, 30.0], 14.0, p.hover);
    }
    st.canvas.text("添加账号", [304.0, 348.0 + extra, 72.0, 30.0], F_MENU, p.accent);

    let pending: usize = st.rows.iter().filter(|r| !r.embedded).count();
    st.canvas.fill(
        [154.0, 398.0 + extra, 90.0, 38.0],
        19.0,
        if st.hover == 4 { p.hover } else { p.muted },
    );
    st.canvas.text("返回设置", [154.0, 398.0 + extra, 90.0, 38.0], F_BTN, p.ink);
    let ok_label = if pending > 0 {
        format!("一键接入 ({pending})")
    } else {
        "完成".to_owned()
    };
    st.canvas.fill(
        [254.0, 398.0 + extra, 122.0, 38.0],
        19.0,
        if st.busy {
            p.muted
        } else if st.hover == 5 {
            p.indicator
        } else {
            p.accent
        },
    );
    st.canvas.text(
        &ok_label,
        [254.0, 398.0 + extra, 122.0, 38.0],
        F_BTN,
        if st.busy { p.minor } else { p.on_accent },
    );
    st.canvas.finish(w);
}

unsafe extern "system" fn manage_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    let ptr = GetWindowLongPtrW(w, GWLP_USERDATA) as *mut ManageState<'static>;
    if ptr.is_null() {
        return DefWindowProcW(w, m, wp, lp);
    }
    let st = &mut *ptr;
    match m {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut ps);
            paint_manage(w, dc, st);
            EndPaint(w, &ps);
            return 0;
        }
        WM_PRINTCLIENT => {
            paint_manage(w, wp as HDC, st);
            return 0;
        }
        ui::DIALOG_REFRESH => {
            let (rows, status, qq_classic_count) = (st.on_action)(ManageAction::Refresh);
            st.rows = rows;
            st.status = status;
            st.qq_classic_count = qq_classic_count;
            sync_dialog_size(w, 400, manage_height_dip(st.qq_classic_count));
            InvalidateRect(w, null(), 0);
            return 0;
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) as i16) as f32;
            let max_s = (st.rows.len() as f32 * 60.0 - 246.0).max(0.0);
            st.scroll = (st.scroll - delta * 0.35).clamp(0.0, max_s);
            InvalidateRect(w, null(), 0);
            return 0;
        }
        WM_MOUSEMOVE => {
            let dpi = GetDpiForWindow(w).max(96) as f32;
            let hit = manage_hit(
                st,
                (lp & 0xffff) as i16 as f32 * 96.0 / dpi,
                ((lp >> 16) as i16 as f32) * 96.0 / dpi,
            );
            if st.hover != hit {
                st.hover = hit;
                InvalidateRect(w, null(), 0);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            if st.busy {
                return 0;
            }
            let dpi = GetDpiForWindow(w).max(96) as f32;
            let hit = manage_hit(
                st,
                (lp & 0xffff) as i16 as f32 * 96.0 / dpi,
                ((lp >> 16) as i16 as f32) * 96.0 / dpi,
            );
            match hit {
                1 => {
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                2 => {
                    let (rows, status, qq_classic_count) = (st.on_action)(ManageAction::Refresh);
                    st.rows = rows;
                    st.status = status;
                    st.qq_classic_count = qq_classic_count;
                    sync_dialog_size(w, 400, manage_height_dip(st.qq_classic_count));
                    InvalidateRect(w, null(), 0);
                }
                3 => {
                    st.next = Some(ManageAction::OpenAdd);
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                4 => {
                    st.next = Some(ManageAction::BackSettings);
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                5 => {
                    // 仅提交确认这一刻处于独立状态的候选窗口 ID，禁用重复提交
                    let ids: Vec<u64> = st
                        .rows
                        .iter()
                        .filter(|r| !r.embedded)
                        .map(|r| r.id)
                        .collect();
                    if ids.is_empty() {
                        st.done = true;
                        PostMessageW(w, WM_NULL, 0, 0);
                    } else {
                        st.busy = true;
                        InvalidateRect(w, null(), 0);
                        let (rows, status, qq_classic_count) =
                            (st.on_action)(ManageAction::AttachAll(ids));
                        st.busy = false;
                        st.rows = rows;
                        st.status = status;
                        st.qq_classic_count = qq_classic_count;
                        sync_dialog_size(w, 400, manage_height_dip(st.qq_classic_count));
                        InvalidateRect(w, null(), 0);
                    }
                }
                h if h >= 100 => {
                    let idx = ((h - 100) / 2) as usize;
                    let is_locate = (h - 100) % 2 == 1;
                    if let Some(row) = st.rows.get(idx) {
                        let act = if is_locate {
                            ManageAction::Locate(row.id)
                        } else if row.embedded {
                            ManageAction::Detach(row.id)
                        } else {
                            ManageAction::Attach(row.id)
                        };
                        let (rows, status, qq_classic_count) = (st.on_action)(act);
                        st.rows = rows;
                        st.status = status;
                        st.qq_classic_count = qq_classic_count;
                        sync_dialog_size(w, 400, manage_height_dip(st.qq_classic_count));
                        InvalidateRect(w, null(), 0);
                    }
                }
                _ => {}
            }
            return 0;
        }
        WM_KEYDOWN if wp as u16 == VK_ESCAPE => {
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
            return 0;
        }
        WM_CLOSE => {
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(w, m, wp, lp)
}

pub unsafe fn show_manage(
    host: HWND,
    dark: bool,
    rows: Vec<ManageRow>,
    status: String,
    qq_classic_count: usize,
    on_open: impl FnOnce(HWND),
    on_action: &mut dyn FnMut(ManageAction) -> (Vec<ManageRow>, String, usize),
) -> Option<ManageAction> {
    let Ok(canvas) = Canvas::new() else { return None };
    let module = GetModuleHandleW(null());
    let cls = w!("FocusWindow.Manage");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(manage_proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let (dw, dh) = (scale(400, dpi), scale(manage_height_dip(qq_classic_count), dpi));
    let mut hr = RECT::default();
    GetWindowRect(host, &mut hr);
    let (x, y) = clamp_to_monitor(
        (hr.left + hr.right - dw) / 2,
        (hr.top + hr.bottom - dh) / 2,
        dw,
        dh,
        POINT {
            x: (hr.left + hr.right) / 2,
            y: (hr.top + hr.bottom) / 2,
        },
    );
    let mut state = ManageState {
        dark,
        rows,
        status,
        qq_classic_count,
        scroll: 0.0,
        hover: 0,
        busy: false,
        done: false,
        next: None,
        canvas,
        on_action,
    };
    let dlg = CreateWindowExW(
        0,
        cls,
        w!("窗口管理"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        dw,
        dh,
        host,
        null_mut(),
        module,
        null(),
    );
    if dlg.is_null() {
        return None;
    }
    on_open(dlg);
    SetWindowLongPtrW(dlg, GWLP_USERDATA, (&mut state as *mut ManageState<'_>) as isize);
    apply_rounded_window(dlg, dark, palette(dark));
    let scrim = ui::Scrim::create(host, dlg, dark);
    EnableWindow(host, 0);
    scrim.show();
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(dlg);
    let mut msg = MSG::default();
    while !state.done && IsWindow(dlg) != 0 && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(host, 1);
    if IsWindow(dlg) != 0 {
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        DestroyWindow(dlg);
    }
    drop(scrim);
    SetForegroundWindow(host);
    state.next
}

// =========================================================================
// 4. 400 DIP 添加账号与具体候选窗口选择弹窗（对齐 orbit.html#add）
// =========================================================================
struct AddState<'a> {
    dark: bool,
    candidates: Vec<ManageRow>,
    qq_classic_count: usize,
    refresh_seq: u32,
    feedback: Option<(String, bool)>,
    hover: i32,
    done: bool,
    canvas: Canvas,
    on_action: &'a mut dyn FnMut(AddAction) -> (Vec<ManageRow>, usize, bool),
}

impl AddState<'_> {
    fn sync_feedback(&mut self) {
        if self.refresh_seq > 0 {
            self.feedback = Some(add_refresh_feedback(
                self.candidates.len(),
                self.qq_classic_count,
                self.refresh_seq,
            ));
        }
    }
}

const ADD_TIP_Y: f32 = 206.0;
const ADD_TIP_H: f32 = 28.0;
const ADD_BANNER_H: f32 = 52.0;

fn add_banner_h(qq_classic_count: usize) -> f32 {
    if qq_classic_count > 0 {
        ADD_BANNER_H
    } else {
        ADD_TIP_H
    }
}

fn add_section_y(qq_classic_count: usize) -> f32 {
    ADD_TIP_Y + add_banner_h(qq_classic_count) + 12.0
}

fn add_list_y(qq_classic_count: usize) -> f32 {
    add_section_y(qq_classic_count) + 26.0
}

fn add_status_y(qq_classic_count: usize) -> f32 {
    add_list_y(qq_classic_count) + 160.0
}

fn add_footer_y(qq_classic_count: usize) -> f32 {
    add_status_y(qq_classic_count) + 26.0
}

fn add_height_dip(qq_classic_count: usize) -> i32 {
    (add_footer_y(qq_classic_count) + 38.0 + 20.0) as i32
}

fn add_refresh_feedback(
    candidates: usize,
    qq_classic_count: usize,
    refresh_seq: u32,
) -> (String, bool) {
    let prefix = if refresh_seq > 1 {
        format!("已刷新({refresh_seq})")
    } else {
        "已刷新".to_owned()
    };
    if qq_classic_count > 0 {
        let msg = if candidates > 0 {
            format!("{prefix}：待接入 {candidates} 个，另有 {qq_classic_count} 个 QQ 经典模式")
        } else {
            format!("{prefix}：检测到 {qq_classic_count} 个 QQ 经典模式，请切换「效率模式」")
        };
        (msg, true)
    } else if candidates > 0 {
        (format!("{prefix}，发现 {candidates} 个待接入窗口"), false)
    } else {
        (format!("{prefix}，暂未发现可接入窗口"), false)
    }
}

// 1=close, 2=launch wechat, 3=launch qq, 4=refresh, 5=done, 100+i*2=attach, 100+i*2+1=locate
fn add_hit_raw(candidates_len: usize, qq_classic_count: usize, dx: f32, dy: f32) -> i32 {
    if (352.0..=384.0).contains(&dx) && (18.0..=50.0).contains(&dy) {
        return 1;
    }
    if (92.0..=196.0).contains(&dy) {
        if (24.0..=134.0).contains(&dx) { return 2; }
        if (145.0..=255.0).contains(&dx) { return 3; }
        if (266.0..=376.0).contains(&dx) { return 6; }
    }
    let list_y = add_list_y(qq_classic_count);
    for i in 0..candidates_len.min(3) {
        let y = list_y + i as f32 * 52.0;
        if dy >= y && dy < y + 52.0 {
            if (312.0..=376.0).contains(&dx) && (y + 10.0..=y + 42.0).contains(&dy) {
                return 100 + (i as i32) * 2;
            }
            if (246.0..=304.0).contains(&dx) && (y + 10.0..=y + 42.0).contains(&dy) {
                return 100 + (i as i32) * 2 + 1;
            }
        }
    }
    let footer_y = add_footer_y(qq_classic_count);
    if (footer_y..=footer_y + 38.0).contains(&dy) {
        if (24.0..=114.0).contains(&dx) {
            return 4;
        }
        if (292.0..=376.0).contains(&dx) {
            return 5;
        }
    }
    0
}

fn add_hit(st: &AddState<'_>, dx: f32, dy: f32) -> i32 {
    add_hit_raw(st.candidates.len(), st.qq_classic_count, dx, dy)
}

unsafe fn paint_add(w: HWND, dc: HDC, st: &mut AddState<'_>) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let s = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
    let p = palette(st.dark);
    st.canvas.clear(p.paper);
    if !p.dark || p.high_contrast {
        st.canvas
            .stroke([0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)], 18.0, 1.0, p.divider);
    }
    st.canvas.text("添加账号", [24.0, 20.0, 280.0, 28.0], F_HEAD, p.ink);
    if st.hover == 1 {
        st.canvas.fill([352.0, 18.0, 32.0, 32.0], 16.0, p.hover);
    }
    st.canvas.text("×", [352.0, 17.0, 32.0, 32.0], F_BTN, p.minor);
    st.canvas.text("启动应用，或从下方选择已发现的独立窗口接入。", [24.0, 56.0, cw - 48.0, 22.0], F_SUB, p.minor);

    for (hit, x, kind) in [(2, 24.0, Kind::WeChat), (3, 145.0, Kind::Qq), (6, 266.0, Kind::ChatGpt)] {
        let box_ = [x, 92.0, 110.0, 104.0];
        st.canvas.fill(box_, 16.0, if st.hover == hit { p.hover } else { p.muted });
        st.canvas.draw_platform_badge(x + 37.0, 112.0, 36.0, kind);
        st.canvas.text(kind.label(), [x, 156.0, 110.0, 24.0], F_BTN, p.ink);
    }

    // 双层互斥提示：无经典模式时展示轻量常驻行，检出经典模式时同位展开为黄色引导横幅。
    if st.qq_classic_count > 0 {
        st.canvas.draw_qq_classic_banner(
            [24.0, ADD_TIP_Y, cw - 48.0, ADD_BANNER_H],
            st.qq_classic_count,
            p,
        );
    } else {
        st.canvas
            .draw_qq_efficiency_tip([24.0, ADD_TIP_Y, cw - 48.0, ADD_TIP_H], p);
    }

    let section_y = add_section_y(st.qq_classic_count);
    let list_y = add_list_y(st.qq_classic_count);
    let status_y = add_status_y(st.qq_classic_count);
    let footer_y = add_footer_y(st.qq_classic_count);

    st.canvas.text("已发现的独立窗口", [24.0, section_y, 240.0, 20.0], F_MENU, p.ink);
    if st.candidates.is_empty() {
        st.canvas.text(
            "暂无待接入窗口，登录后点下方「刷新发现」。",
            [24.0, list_y + 64.0, cw - 48.0, 24.0],
            F_SUB_C,
            p.minor,
        );
    } else {
        for (i, row) in st.candidates.iter().take(3).enumerate() {
            let y = list_y + i as f32 * 52.0;
            st.canvas.draw_platform_badge(24.0, y + 12.0, 26.0, row.kind);
            st.canvas.text(&row.name, [58.0, y + 6.0, 180.0, 22.0], F_ACC, p.ink);
            st.canvas.text(
                &format!("{} · PID {}", row.kind.label(), row.pid),
                [58.0, y + 28.0, 180.0, 18.0],
                F_SUB,
                p.minor,
            );
            let att = 100 + (i as i32) * 2;
            let loc = att + 1;
            st.canvas.fill([246.0, y + 10.0, 58.0, 30.0], 15.0, if st.hover == loc { p.hover } else { p.muted });
            st.canvas.text("定位", [246.0, y + 10.0, 58.0, 30.0], F_SUB_C, p.ink);
            st.canvas.fill([312.0, y + 10.0, 64.0, 30.0], 15.0, if st.hover == att { p.indicator } else { p.accent });
            st.canvas.text("接入", [312.0, y + 10.0, 64.0, 30.0], F_SUB_C, p.on_accent);
            st.canvas.fill([24.0, y + 51.0, cw - 48.0, 1.0], 0.0, p.divider);
        }
    }

    if let Some((msg, is_warn)) = &st.feedback {
        let fg = if *is_warn {
            ui::qq_classic_warn_fg(p)
        } else if !st.candidates.is_empty() {
            p.accent
        } else if p.high_contrast {
            p.ink
        } else {
            p.minor
        };
        st.canvas.text(msg, [24.0, status_y, cw - 48.0, 20.0], F_SUB, fg);
    }

    if st.hover == 4 {
        st.canvas.fill([18.0, footer_y, 96.0, 38.0], 19.0, p.hover);
    }
    st.canvas.text("刷新发现", [24.0, footer_y, 84.0, 38.0], F_MENU, p.accent);
    st.canvas.fill([292.0, footer_y, 84.0, 38.0], 19.0, if st.hover == 5 { p.hover } else { p.muted });
    st.canvas.text("完成", [292.0, footer_y, 84.0, 38.0], F_BTN, p.ink);
    st.canvas.finish(w);
}

unsafe extern "system" fn add_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    let ptr = GetWindowLongPtrW(w, GWLP_USERDATA) as *mut AddState<'static>;
    if ptr.is_null() {
        return DefWindowProcW(w, m, wp, lp);
    }
    let st = &mut *ptr;
    match m {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut ps);
            paint_add(w, dc, st);
            EndPaint(w, &ps);
            return 0;
        }
        WM_PRINTCLIENT => {
            paint_add(w, wp as HDC, st);
            return 0;
        }
        ui::DIALOG_REFRESH => {
            let (rows, qq_classic_count, _) = (st.on_action)(AddAction::Refresh);
            st.candidates = rows;
            st.qq_classic_count = qq_classic_count;
            st.sync_feedback();
            sync_dialog_size(w, 400, add_height_dip(st.qq_classic_count));
            InvalidateRect(w, null(), 0);
            return 0;
        }
        WM_MOUSEMOVE => {
            let dpi = GetDpiForWindow(w).max(96) as f32;
            let hit = add_hit(
                st,
                (lp & 0xffff) as i16 as f32 * 96.0 / dpi,
                ((lp >> 16) as i16 as f32) * 96.0 / dpi,
            );
            if st.hover != hit {
                st.hover = hit;
                InvalidateRect(w, null(), 0);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let dpi = GetDpiForWindow(w).max(96) as f32;
            match add_hit(
                st,
                (lp & 0xffff) as i16 as f32 * 96.0 / dpi,
                ((lp >> 16) as i16 as f32) * 96.0 / dpi,
            ) {
                1 | 5 => {
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                2 => {
                    let (rows, qq_classic_count, close) =
                        (st.on_action)(AddAction::Launch(Kind::WeChat));
                    st.candidates = rows;
                    st.qq_classic_count = qq_classic_count;
                    if close {
                        st.done = true;
                        PostMessageW(w, WM_NULL, 0, 0);
                    } else {
                        st.sync_feedback();
                        sync_dialog_size(w, 400, add_height_dip(st.qq_classic_count));
                        InvalidateRect(w, null(), 0);
                    }
                }
                hit @ (3 | 6) => {
                    let kind = if hit == 6 { Kind::ChatGpt } else { Kind::Qq };
                    let (rows, qq_classic_count, close) =
                        (st.on_action)(AddAction::Launch(kind));
                    st.candidates = rows;
                    st.qq_classic_count = qq_classic_count;
                    if close {
                        st.done = true;
                        PostMessageW(w, WM_NULL, 0, 0);
                    } else {
                        st.sync_feedback();
                        sync_dialog_size(w, 400, add_height_dip(st.qq_classic_count));
                        InvalidateRect(w, null(), 0);
                    }
                }
                4 => {
                    let (rows, qq_classic_count, _) = (st.on_action)(AddAction::Refresh);
                    st.candidates = rows;
                    st.qq_classic_count = qq_classic_count;
                    st.refresh_seq = st.refresh_seq.saturating_add(1);
                    st.sync_feedback();
                    sync_dialog_size(w, 400, add_height_dip(st.qq_classic_count));
                    InvalidateRect(w, null(), 0);
                }
                h if h >= 100 => {
                    let idx = ((h - 100) / 2) as usize;
                    let is_locate = (h - 100) % 2 == 1;
                    if let Some(row) = st.candidates.get(idx) {
                        let act = if is_locate {
                            AddAction::Locate(row.id)
                        } else {
                            AddAction::Attach(row.id)
                        };
                        let (rows, qq_classic_count, close) = (st.on_action)(act);
                        st.candidates = rows;
                        st.qq_classic_count = qq_classic_count;
                        if close {
                            st.done = true;
                            PostMessageW(w, WM_NULL, 0, 0);
                        } else {
                            st.sync_feedback();
                            sync_dialog_size(w, 400, add_height_dip(st.qq_classic_count));
                            InvalidateRect(w, null(), 0);
                        }
                    }
                }
                _ => {}
            }
            return 0;
        }
        WM_KEYDOWN if wp as u16 == VK_ESCAPE => {
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
            return 0;
        }
        WM_CLOSE => {
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(w, m, wp, lp)
}

pub unsafe fn show_add(
    host: HWND,
    dark: bool,
    candidates: Vec<ManageRow>,
    qq_classic_count: usize,
    on_open: impl FnOnce(HWND),
    on_action: &mut dyn FnMut(AddAction) -> (Vec<ManageRow>, usize, bool),
) {
    let Ok(canvas) = Canvas::new() else { return };
    let module = GetModuleHandleW(null());
    let cls = w!("FocusWindow.Add");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(add_proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let (dw, dh) = (scale(400, dpi), scale(add_height_dip(qq_classic_count), dpi));
    let mut hr = RECT::default();
    GetWindowRect(host, &mut hr);
    let (x, y) = clamp_to_monitor(
        (hr.left + hr.right - dw) / 2,
        (hr.top + hr.bottom - dh) / 2,
        dw,
        dh,
        POINT {
            x: (hr.left + hr.right) / 2,
            y: (hr.top + hr.bottom) / 2,
        },
    );
    let mut state = AddState {
        dark,
        candidates,
        qq_classic_count,
        refresh_seq: 0,
        feedback: None,
        hover: 0,
        done: false,
        canvas,
        on_action,
    };
    let dlg = CreateWindowExW(
        0,
        cls,
        w!("添加窗口"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        dw,
        dh,
        host,
        null_mut(),
        module,
        null(),
    );
    if dlg.is_null() {
        return;
    }
    on_open(dlg);
    SetWindowLongPtrW(dlg, GWLP_USERDATA, (&mut state as *mut AddState<'_>) as isize);
    apply_rounded_window(dlg, dark, palette(dark));
    let scrim = ui::Scrim::create(host, dlg, dark);
    EnableWindow(host, 0);
    scrim.show();
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(dlg);
    let mut msg = MSG::default();
    while !state.done && IsWindow(dlg) != 0 && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(host, 1);
    if IsWindow(dlg) != 0 {
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        DestroyWindow(dlg);
    }
    drop(scrim);
    SetForegroundWindow(host);
}

// =========================================================================
// 5. 400 DIP 快捷键说明弹窗（对齐 orbit.html#keys）
// =========================================================================
struct ShortcutsState {
    dark: bool,
    hover: i32,
    back_to_settings: bool,
    done: bool,
    canvas: Canvas,
}

fn shortcuts_hit(dx: f32, dy: f32) -> i32 {
    if (352.0..=384.0).contains(&dx) && (18.0..=50.0).contains(&dy) {
        1
    } else if (188.0..=278.0).contains(&dx) && (418.0..=456.0).contains(&dy) {
        2
    } else if (288.0..=376.0).contains(&dx) && (418.0..=456.0).contains(&dy) {
        3
    } else {
        0
    }
}

unsafe fn paint_shortcuts(w: HWND, dc: HDC, st: &mut ShortcutsState) {
    let r = rect(w);
    let dpi = GetDpiForWindow(w).max(96);
    if !st.canvas.begin(dc, r, dpi) {
        return;
    }
    let s = 96.0 / dpi as f32;
    let (cw, ch) = (r.right as f32 * s, r.bottom as f32 * s);
    let p = palette(st.dark);
    st.canvas.clear(p.paper);
    if !p.dark || p.high_contrast {
        st.canvas
            .stroke([0.5, 0.5, (cw - 1.0).max(0.0), (ch - 1.0).max(0.0)], 18.0, 1.0, p.divider);
    }
    st.canvas.text("快捷键", [24.0, 20.0, 260.0, 28.0], F_HEAD, p.ink);
    if st.hover == 1 {
        st.canvas.fill([352.0, 18.0, 32.0, 32.0], 16.0, p.hover);
    }
    st.canvas.text("×", [352.0, 17.0, 32.0, 32.0], F_BTN, p.minor);
    st.canvas.text(
        "仅焦点在侧栏时生效，进入聊天后由客户端处理。",
        [24.0, 56.0, cw - 48.0, 20.0],
        F_SUB,
        p.minor,
    );

    let keys = [
        ("只看未读 / 显示全部", "Alt + U"),
        ("下一个未读", "Alt + ↓"),
        ("收展侧栏", "Alt + B"),
        ("打开账号菜单", "Shift + F10"),
        ("修改备注与标识", "F2"),
        ("移动账号顺序", "Ctrl + ↑ / ↓"),
        ("刷新发现窗口", "F5"),
        ("关闭浮层 / 取消", "Esc"),
    ];
    for (i, (label, combo)) in keys.iter().enumerate() {
        let y = 90.0 + i as f32 * 39.0;
        st.canvas.text(label, [24.0, y, 220.0, 38.0], F_MENU, p.ink);
        let kw = (st.canvas.measure_text(combo, F_SUB) + 18.0).max(46.0);
        let kx = cw - 24.0 - kw;
        st.canvas.fill([kx, y + 7.0, kw, 24.0], 6.0, p.muted);
        st.canvas.stroke([kx, y + 7.0, kw, 24.0], 6.0, 1.0, p.divider);
        st.canvas.text(combo, [kx, y + 7.0, kw, 24.0], F_SUB_C, p.ink);
        st.canvas.fill([24.0, y + 38.0, cw - 48.0, 1.0], 0.0, p.divider);
    }

    st.canvas.fill([188.0, 418.0, 90.0, 38.0], 19.0, if st.hover == 2 { p.hover } else { p.muted });
    st.canvas.text("返回设置", [188.0, 418.0, 90.0, 38.0], F_BTN, p.ink);
    st.canvas.fill([288.0, 418.0, 88.0, 38.0], 19.0, if st.hover == 3 { p.indicator } else { p.accent });
    st.canvas.text("完成", [288.0, 418.0, 88.0, 38.0], F_BTN, p.on_accent);
    st.canvas.finish(w);
}

unsafe extern "system" fn shortcuts_proc(w: HWND, m: u32, wp: usize, lp: isize) -> isize {
    let ptr = GetWindowLongPtrW(w, GWLP_USERDATA) as *mut ShortcutsState;
    if ptr.is_null() {
        return DefWindowProcW(w, m, wp, lp);
    }
    let st = &mut *ptr;
    match m {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(w, &mut ps);
            paint_shortcuts(w, dc, st);
            EndPaint(w, &ps);
            return 0;
        }
        WM_PRINTCLIENT => {
            paint_shortcuts(w, wp as HDC, st);
            return 0;
        }
        WM_MOUSEMOVE => {
            let dpi = GetDpiForWindow(w).max(96) as f32;
            let hit = shortcuts_hit(
                (lp & 0xffff) as i16 as f32 * 96.0 / dpi,
                ((lp >> 16) as i16 as f32) * 96.0 / dpi,
            );
            if st.hover != hit {
                st.hover = hit;
                InvalidateRect(w, null(), 0);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let dpi = GetDpiForWindow(w).max(96) as f32;
            match shortcuts_hit(
                (lp & 0xffff) as i16 as f32 * 96.0 / dpi,
                ((lp >> 16) as i16 as f32) * 96.0 / dpi,
            ) {
                1 | 3 => {
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                2 => {
                    st.back_to_settings = true;
                    st.done = true;
                    PostMessageW(w, WM_NULL, 0, 0);
                }
                _ => {}
            }
            return 0;
        }
        WM_KEYDOWN if wp as u16 == VK_ESCAPE => {
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
            return 0;
        }
        WM_CLOSE => {
            st.done = true;
            PostMessageW(w, WM_NULL, 0, 0);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(w, m, wp, lp)
}

pub unsafe fn show_shortcuts(host: HWND, dark: bool) -> bool {
    let Ok(canvas) = Canvas::new() else { return false };
    let module = GetModuleHandleW(null());
    let cls = w!("FocusWindow.Shortcuts");
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(shortcuts_proc),
        lpszClassName: cls,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let dpi = GetDpiForWindow(host).max(96) as i32;
    let (dw, dh) = (scale(400, dpi), scale(476, dpi));
    let mut hr = RECT::default();
    GetWindowRect(host, &mut hr);
    let (x, y) = clamp_to_monitor(
        (hr.left + hr.right - dw) / 2,
        (hr.top + hr.bottom - dh) / 2,
        dw,
        dh,
        POINT {
            x: (hr.left + hr.right) / 2,
            y: (hr.top + hr.bottom) / 2,
        },
    );
    let mut state = ShortcutsState {
        dark,
        hover: 0,
        back_to_settings: false,
        done: false,
        canvas,
    };
    let dlg = CreateWindowExW(
        0,
        cls,
        w!("快捷键"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        dw,
        dh,
        host,
        null_mut(),
        module,
        null(),
    );
    if dlg.is_null() {
        return false;
    }
    SetWindowLongPtrW(dlg, GWLP_USERDATA, (&mut state as *mut ShortcutsState) as isize);
    apply_rounded_window(dlg, dark, palette(dark));
    let scrim = ui::Scrim::create(host, dlg, dark);
    EnableWindow(host, 0);
    scrim.show();
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(dlg);
    let mut msg = MSG::default();
    while !state.done && IsWindow(dlg) != 0 && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    EnableWindow(host, 1);
    if IsWindow(dlg) != 0 {
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        DestroyWindow(dlg);
    }
    drop(scrim);
    SetForegroundWindow(host);
    state.back_to_settings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_dialog_layout_and_hit_coordinates() {
        assert_eq!(add_height_dip(0), 516);
        assert_eq!(add_height_dip(1), 540);
        assert_eq!(add_height_dip(3), 540);
        assert_eq!(add_footer_y(0), 458.0);
        assert_eq!(add_footer_y(1), 482.0);

        // 公共上部按钮
        assert_eq!(add_hit_raw(0, 0, 368.0, 34.0), 1);
        assert_eq!(add_hit_raw(0, 0, 100.0, 140.0), 2);
        assert_eq!(add_hit_raw(0, 0, 200.0, 140.0), 3);
        assert_eq!(add_hit_raw(0, 0, 320.0, 140.0), 6);

        // qq_classic_count == 0：候选列表与底栏命中
        let y0 = add_list_y(0);
        assert_eq!(add_hit_raw(3, 0, 340.0, y0 + 20.0), 100);
        assert_eq!(add_hit_raw(3, 0, 270.0, y0 + 20.0), 101);
        assert_eq!(add_hit_raw(3, 0, 340.0, y0 + 52.0 * 2.0 + 20.0), 104);
        assert_eq!(add_hit_raw(3, 0, 60.0, add_footer_y(0) + 18.0), 4);
        assert_eq!(add_hit_raw(3, 0, 330.0, add_footer_y(0) + 18.0), 5);
        // 状态行区域不误触底栏按钮
        assert_eq!(add_hit_raw(3, 0, 60.0, add_status_y(0) + 10.0), 0);

        // qq_classic_count > 0：横幅展开后下移 24 DIP，旧底栏坐标不再命中
        let y1 = add_list_y(1);
        assert_eq!(y1 - y0, 24.0);
        assert_eq!(add_hit_raw(2, 1, 340.0, y1 + 20.0), 100);
        assert_eq!(add_hit_raw(2, 1, 270.0, y1 + 52.0 + 20.0), 103);
        assert_eq!(add_hit_raw(2, 1, 60.0, add_footer_y(1) + 18.0), 4);
        assert_eq!(add_hit_raw(2, 1, 330.0, add_footer_y(1) + 18.0), 5);
        assert_eq!(add_hit_raw(2, 1, 60.0, add_footer_y(0) + 10.0), 0);
    }

    #[test]
    fn add_and_manage_feedback_texts_fit_dialog_width() {
        let (none1, warn0) = add_refresh_feedback(0, 0, 1);
        let (none2, _) = add_refresh_feedback(0, 0, 2);
        assert!(!warn0);
        assert_ne!(none1, none2, "repeated refresh must visibly update feedback");

        let (found1, warn_found) = add_refresh_feedback(3, 0, 1);
        assert!(!warn_found);
        assert!(found1.contains("3"));

        let (classic_only, warn_c1) = add_refresh_feedback(0, 2, 1);
        assert!(warn_c1);
        assert!(classic_only.contains("2") && classic_only.contains("效率模式"));

        let (classic_both, warn_c2) = add_refresh_feedback(3, 2, 2);
        assert!(warn_c2);
        assert!(classic_both.contains("3") && classic_both.contains("2"));

        unsafe {
            let canvas = Canvas::new().expect("Canvas::new");
            let cases = [
                add_refresh_feedback(0, 0, 1).0,
                add_refresh_feedback(0, 0, 99).0,
                add_refresh_feedback(99, 0, 99).0,
                add_refresh_feedback(0, 99, 1).0,
                add_refresh_feedback(0, 99, 99).0,
                add_refresh_feedback(99, 99, 1).0,
                add_refresh_feedback(99, 99, 99).0,
                manage_refresh_status(99, 0),
                manage_refresh_status(99, 99),
            ];
            // 400 DIP 弹窗内左右各 24 DIP 边距 -> 文本区宽 352 DIP
            for text in cases {
                let w = canvas.measure_text(&text, F_SUB);
                assert!(
                    w <= 352.0,
                    "dialog status text too wide for 400 DIP dialog ({w} > 352): {text}"
                );
            }
        }
    }
}


#[test]
fn settings_workarea_and_scroll_keep_footer_accessible(){
    let work=RECT{left:-1920,top:0,right:0,bottom:1040};
    let r=fit_settings_rect(work,(648,1125),POINT{x:-960,y:520});
    assert!(r.left>=work.left+8&&r.right<=work.right-8);
    assert!(r.top>=work.top+8&&r.bottom<=work.bottom-8);
    let h=(r.bottom-r.top) as f32/1.5;
    let scroll=settings_scroll_max(h);
    assert!(scroll>0.0);
    let update=updater::UpdateView::Idle;
    assert_eq!(settings_view_hit(&update,396.0,32.0,h,scroll),1);
    assert_eq!(settings_view_hit(&update,365.0,h-38.0,h,0.0),2);
    assert_eq!(settings_view_hit(&update,60.0,h-38.0,h,scroll),3);
    assert_eq!(settings_view_hit(&update,60.0,640.0-scroll,h,scroll),30);
    assert_eq!(settings_view_hit(&update,360.0,558.0-scroll,h,scroll),40);
    assert_eq!(settings_view_hit(&update,330.0,640.0-scroll,h,scroll),32);
}
