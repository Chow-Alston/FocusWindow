# FocusWindow Unified Workspace — 开发契约

基线：v1.3.0（MIT，保留版权与许可证）。不合入 v1.3.1+ 专有实现。Windows 11 x64。

## 范围
- 仅支持微信、QQ、Windows 原生 ChatGPT 应用。v1.3.0 Windows 客户端枚举本来只有微信和 QQ；不新增企业微信、钉钉、飞书。
- ChatGPT 必须为官方原生应用的真实 HWND；不使用 WebView2、PWA、浏览器网页或网页降级。需验证 Work、本地文件与 Skydive 操作、弹窗和输入焦点。
- 微信与 QQ 捕获未登录窗口；登录后 HWND 替换仍留在同一个应用槽。QQ 效率模式的主窗口规则与登录窗口规则分开。
- 三项启动偏好独立。关闭只禁止自动启动，不隐藏应用入口。常驻侧栏不依赖已有账号，保留已有多账号能力。
- ChatGPT 手动与自动启动统一经过 Clash Verge 进程检查、必要时打开其独立窗口、实际 HTTPS 可达性检查；禁止固定等待后盲目启动。网络失败显示状态及重试；不得阻塞其他应用。不得擅自变更代理配置。
- 仅允许 Clash Verge 启动为独立窗口；Windows 自启项除外。窗口捕获不注入第三方客户端，不读取聊天正文、不保存登录凭据。第三方进程可能自行显示窗口，未通过实机验证不得承诺零闪现。
- 同一宿主内至少左右分屏两个不同应用；侧栏收展、缩放、DPI 改变重新计算区域。小窗口不强行裁掉登录控件。
- 更新源隔离为本 fork，避免更新到上游专有版。

## 当前开发实现
- 已接入三应用常驻侧栏、独立启动偏好、应用状态、启动工作线程、ChatGPT Store 原生应用激活和 Clash Verge 门控。
- 微信、QQ 使用隐藏启动请求并在 HWND 创建/显示阶段加速扫描；按程序身份、窗口类、标题和几何验证候选窗口。登录后替代 HWND 进入同一工作空间，旧隐藏登录窗口在符合身份条件时释放。
- 分屏直接入口、两应用组合选择、鼠标分割线调节、配置持久化和侧栏/窗口尺寸重排均已接入。
- 新配置自动启动默认关闭，避免首次打开预览版即拉起未验证的客户端。用户可在设置中独立开启。
- 首轮 Windows GitHub Actions 已完成编译、工作空间单元测试与预览 EXE 构建；新提交必须重新跑 CI。CI 不等于真实第三方应用实机验收。
- 可选安装位置配置：同 EXE 目录的 JSON 中 `workspace.wechat_path`、`workspace.qq_path`、`workspace.clash_verge_path`，只接受与类型相符的绝对 EXE 路径。ChatGPT 通过官方 Store 应用标识激活，不回退网页。
- 仍待实机验收：微信/QQ 具体登录窗口类、同/跨 PID 切换、第三方窗口零闪现（隐藏启动请求不是强制约束）、ChatGPT 包身份与本地 Work/Skydive、网络可达性与系统代理、Clash 独立窗口、双屏 DPI、退出恢复、原有多账号和未读功能。QQ 主窗口保持效率模式要求。分屏宽度不足时回退单窗而不裁切客户端。
- 默认退出保留上游安全恢复窗口行为，不强杀客户端；用户未指定退出时应关闭哪些应用。

## 回归验证
- Windows CI 包含独立桌面模拟登录窗口、三入口、独立自动启动开关、真实 HWND 父子关系、登录替换和分屏随侧栏收展变化的集成测试。该测试不运行真实腾讯/OpenAI 客户端；仍需以实机结果验收。

## 2026-12-31 实机反馈修正
- 用户截图确认微信登录界面已嵌入、登录后主窗显示与未读计数正常。
- 新版 ChatGPT 实际使用 OpenAI.Codex 包身份；修正旧版只匹配 OpenAI.ChatGPT 的启动和窗口检测。按注册包家族校验、优先新版、兼容经典版，并在未授权接管前仅显示已存在窗口状态。
- 侧栏区分应用状态（运行中）和账号/窗口状态（当前窗口或后台窗口）；收紧应用入口行高并明确分区，不修改系统 DPI 或原生应用缩放。
- 先前隔离桌面分屏集成测试在两窗并列阶段超时；不能将编译通过视为分屏验收通过。真实 ChatGPT 窗口接管仍需用户验证。

## 统一侧栏修订
- 三应用入口与原有账号列表合并成同一套原版 40 DIP 头像行。每个应用的首个真实账号替换占位图标；额外微信/QQ账号保留原有独立行、备注、头像及未读角标。ChatGPT 一直使用品牌结形矢量图标（Simple Icons v11.15.0，CC0 图标集合，品牌商标归原所有者）。
- 分屏按钮移至固定操作区，添加更多账号保留；只看未读仍保留每种应用的入口。原版滚动、账号点击/右键及拖动索引继续使用同一账号索引。
- 修正上一提交 PowerShell 字符串被错误展开造成的编译错误。新构建与真实客户端表现仍需验证。

## v1.4.0-preview.1
- Transparent theme-colored ChatGPT vector; actual account order retained; missing app placeholders appended. ChatGPT added to launch dialog and stable order key.
- Recognize registered full-trust app executable paths as fallback to package identity; broaden native window discovery and attempt capture of independently opened ChatGPT. Actual app HWND/SetParent behavior still requires Windows validation.
- WeChat: additional UIA classes and bounded visible own-avatar crop fallback, no guaranteed compatible version; public reports show account-specific UIA tree availability. QQ: HTTPS Tencent CDN 640 request only when own QQ number explicitly appears in avatar UIA metadata; otherwise local capture, not inferred from nickname. No guaranteed HD if number absent or CDN fails.
- Versioned artifact and EXE; shared FocusWindow.json for versioned executable names.

- 上游公开 issue #43 明确报告 Win10 21H2 + 微信 4.2.1.57 在 FocusWindow v1.4.6 已能读取头像与昵称（https://github.com/Oct1AtJoe/FocusWindow/issues/43）；因此不建议先降级微信。本分支仅使用 MIT v1.3.0 基线独立实现补采，不复制后来专有实现。

## v1.4.0-preview.2 — QQ avatar quality
- Try Tencent original-size (0 and omitted), preset 5, 640 and second CDN endpoints concurrently, only for verified self QQ number. Rank decoded image side first, byte size as tie-breaker (not proof of visual detail). Bound each response to 8 MiB, decoder to 4096 px per side, retain at most 1024 px after high-quality reduction. No fixed 640-source requirement. Never downgrade a fetched high-resolution avatar to a small screenshot.
- Inspect own profile/own avatar UIA labels; if no unambiguous number is exposed, retain local avatar rather than guessing. Offload network from UIA worker and extend QQ request token lifetime; area-prefilter before circular rasterization. No changes to IME, WeChat acquisition, or split behavior in this iteration.

## v1.4.0-preview.3 — account avatar default and settings gear
- Confirmed the MIT baseline and current new-account mode already default to Account. Make discovery use the explicit shared default; keep intentional Initial and Local profile overrides. While waiting for a real avatar show the platform icon, not an initial/number; use captured avatars for logged-in independent windows too. Preserve ChatGPT brand mark.
- Replace inherited circle-and-spokes settings glyph with continuous eight-tooth vector gear outline, same size and theme color. No change to WeChat capture or IME logic. Includes the preview.2 QQ HD retrieval changes.

## v1.4.0-preview.4 — explicit split selection and account identity
- Pair selected by stable runtime window ID rather than platform, including two QQ accounts. Split mode arms without auto-populating; displayed account can be hidden without detach. Default weights WeChat > QQ 22344… > QQ 36315… > other QQ > ChatGPT; full QQ ID only from unambiguous own profile metadata, not guessed from prefix. WeChat visible names numbered only when multiple. Manual swap overrides placement; front layer uses weight. Animated sidebar geometry and swap button; dual active rings. Swap native panes with weighted overlap. **True curved Genie surface morph and full direction-specific opening/closing transitions remain unimplemented in this build**; must implement snapshot/composition path and validate native IME/focus rather than label rectangle animation as Genie. No IME or WeChat capture changes.

## v1.4.0-preview.5 — rectangular Windows-style motion
- User elected Windows-style rectangular fallback rather than unvalidated Genie mesh distortion. 240ms smoothstep geometry interpolation for explicit pane reveal/hide and split composition, left edge anchored to selected sidebar row, right edge slides from outside work area; outgoing pane stays attached until transition completes; existing weighted swap is retained. Respect Windows reduced-motion preference. No screenshot capture or shader dependency. Native panes still resize during motion, so actual third-party rendering/IME smoothness requires Windows acceptance. No claim of exact system DWM minimize animation.

## v1.4.0-preview.6 — icon-to-content morph
- iOS/Stage Manager-inspired 300ms rectangular motion: actual sidebar tile center as left anchor, adaptive rounding on host-owned pane, real sidebar avatar/platform logo on temporary nonactivating layered child, gradually reveal live application underneath; reverse alpha for closing. Right-hand push direction and weighted swap retained. No screenshot, no third-party HWND opacity changes, no forced focus or persistent region. RAII removes overlay and restores pane clipping on completion/cancellation. Native GPU compatibility and perceived smoothness remain Windows acceptance items; fallback to rectangular motion if layered child creation fails. This is a custom crossfade, not Apple's compositor or exact animation.

## v1.4.0-preview.7 — first macOS x86_64 backend
- Both Windows and macOS build in the same push workflow, independent jobs; shared version. macOS 14+ x86_64 compiled on macos-15-intel, ad-hoc signed ZIP and SHA256. Keep original MIT license. Swift/AppKit uses public AX APIs for native window layout, not SetParent (no public equivalent), no screen capture/keyboard injection/browser substitution. This is a first platform preview, not full feature parity.
- Default fresh QQ launch uses --disable-gpu, ChatGPT uses experimental SwiftShader profile --use-gl=angle --use-angle=swiftshader --disable-gpu-compositing, no unflagged fallback; existing processes not forcibly quit/restarted. Actual client rendering flags and app compatibility must be verified on the Hackintosh. Start defaults off, HTTPS gate, per-platform opt-in, restore geometry on exit, simple split/swap. One AX window per platform initially; multi-account and animation parity pending. See macos/README.md.

## v1.4.0-preview.8 — unified rail order and preview update channel
- One weighted default list for running accounts and dormant applications. Persistent `rail_order` overrides default layout; drag either kind of tile, or Ctrl+Up/Down, without launching or selecting it. A platform's placeholder follows the primary account's slot; known secondary accounts use stable identity keys; anonymous secondary IDs are session-only until identity is verified. Original fixed app/QQ weights still determine split defaults and animation layering, not manual sidebar order. Mac rail supports dragging and context-menu up/down with persisted order (one window per platform in current Mac preview).
- Switch Windows updater from /latest redirect to fork releases list; empty list is normal; preview builds accept newer preview channel releases with versioned Windows EXE and GitHub SHA-256 metadata. Build workflow publishes experimental prerelease only when both platform packages exist and hashes verify, retaining explicit native integration result (does not label failed integration stable). User still chooses whether to download/apply.
- Mac build error identified as missing CoreGraphics import in Policy and PolicyTests; add both imports, preserve x86_64 target and compatibility arguments. Native acceptance remains required.


## v1.4.0-preview.10 — native attach and QQ identity recovery
- Preview 8's first build failed both integration and macOS compilation. Its subsequent distinct fix build was mislabeled Preview 8; treat that historical build as the Preview 9-equivalent (not a published tag). The next build is Preview 10 on both platforms.
- Discover strictly identified minimized and tray-hidden messenger main HWNDs without activating them, preserve original hidden state on detach, and avoid consuming identity-probe attempts while hidden. Expand QQ own-profile UIA number recognition; explicit numeric account remark is a manual fallback only, never infer identity from nickname or arbitrary contact numbers. Refresh source avatars when verified identity becomes available and allow bounded HTTPS redirects to Tencent avatar hosts; real QQ account identification and CDN quality still require live validation.
- Allow disjoint split layout on narrower hosts; distinguish a deliberately constrained QQ pane from Classic mode. Native integration gate remains mandatory for publication; add minimized QQ fixture coverage.


## v1.4.0-preview.11 — clipped native push transitions
- Windows native pane transitions use fixed-size rectangular regions, never icon-sized HWNDs or the large avatar overlay. Single-pane reveal/retract uses the sidebar gap; split entry uses the weighted left/right side. The rail and gap move left on entry and restore on exit if auto-folded, with one smoothstep clock. Explicit sidebar choices override automatic restoration.
- Reposition and crop the real native panes during the transition, then fit final geometry and remove masks. Cancel on host size/DPI/visibility changes and respect reduced motion. Two-to-two replacement and explicit swap retain their existing paths. Actual DComp/Chromium rendering still requires live validation; macOS remains its separate native AX backend, not identical Windows HWND animation.
- Extend geometry and native integration regression tests, including both weighted split directions, rail restoration and region cleanup. Preserve dual-platform CI release gate and unique version number.


## v1.4.0-preview.12 — native-window stability and QQ profile identity
- Recognize the actual own-profile label `QQ <number>` without a colon; accept only an exact numeric line, and constrain the alternate profile popup lookup to explicit self-profile controls. Retry active identity probing without exhausting the initial budget. Prefer the original `s=0` avatar endpoint if a high-resolution source is available; retry low-resolution fallback images at a bounded rate. No account numbers are hardcoded.
- Suppress unverified hidden auxiliary HWNDs when a valid main window exists in the same process; merge only positively verified identical QQ account identities, preserve genuine multi-account support and never terminate QQ processes. A separately hidden account in the same PID may need one-time exposure to establish identity.
- Keep real animated HWND containers inside the workspace even if GPU composition ignores the region. Serialize native focus/drag/control/scan events during motion, size native children once per transition, settle geometry before removing masks, and distinguish true Classic-mode style changes from host-driven width changes. Bounded reveal may differ from literal offscreen translation; real client rendering remains unverified.
- Extend regression coverage: profile number syntax, bounded slide geometry, hidden stale HWND, repeated native split transitions and final child alignment. Both platforms use the same unique version and existing strict release gates. macOS backend remains independent.


## v1.4.0-preview.13 — QQ focus sizing and ChatGPT native recovery
- Runtime-only QQ focus override moves the divider to the same extreme allowed by manual dragging (left QQ 90%, right QQ 10%, subject to minimum pane widths). Clicking the other QQ goes directly to the opposite extreme; clicking a non-QQ pane restores the saved ratio. Manual divider drag cancels the override; it never overwrites user preferences by automatic focus. Use one final geometry change rather than repeated live resizes.
- ChatGPT: do not apply animated clipping to layouts involving its native compositor, avoid synthetic screen-coordinate WM_MOVE and WM_NCACTIVATE, stop treating a transient hidden native HWND as app exit, and request bounded reveal/repaint on layout/selection. Track known official process generation separately from window identity; rebind a verified successor and avoid launching duplicates while the tracked process is alive. A genuinely tray-only process without any previous tracked HWND may still require tray activation. Preserve the previous app slot when recovery can be verified. Never terminate the app.
- Add unit and native integration tests for saved ratio restoration and alternating two-QQ extremes. No real ChatGPT renderer or QQ NT hardware/compositor is exercised in CI. macOS backend remains separate and is compiled at the same version; Windows-specific behavior is not claimed on macOS.


## v1.4.0-preview.14 — animated focus divider and actual ChatGPT child ownership
- QQ focus divider uses a 260 ms smoothstep and shared frame ratio for both native panes and the divider. It can retarget from the current frame, preserves the saved ratio, honors reduced motion, and cancels on manual drag or host geometry changes. No animated clipping is introduced for ChatGPT.
- ChatGPT: require a real child window and actual parent, not just GetParent (which can return a popup owner). Repair a verified same-process HWND if the app restores its top-level styles, roll back failed reparent operations, and use bounded child-relative asynchronous fit with final repaint rather than repeated nudge resizes. Keep split visibility independent of stale active selection and guard stale HWND selection. The reported escaped/offset window is consistent with this failure mode but its root cause is not proven without real client diagnostics.
- Extend divider interpolation and native dual-QQ tests; retain all Windows and macOS build, test, SHA256 and release gates. Real ChatGPT/Codex and QQ NT rendering must still be checked on the user's machine; changes apply to Windows, macOS version is synchronized.


## v1.4.0-preview.15 — local QQ NT avatar cache
- Windows: discover redirected Documents/Tencent Files, validated QQ storage path hints, or explicit workspace.qq_data_root / FOCUSWINDOW_QQ_DATA_ROOT. Read only extensionless avatar/user resources, not login databases. Group b_/s_ by resource identifier, deduplicate across folders, require an independently matching large image and a conservative first/second candidate margin. Match normalized circular color, luminance structure and perceptual hash, excluding the status badge. Preserve original cache files; keep up to 1024 pixels per side for rendering. Prefer local HD to network, then existing capture fallback.
- Index file metadata and image signatures incrementally in a per-user local app-data JSON file. Persist UIN mappings only on newly observed identity with a reliable reference; revalidate the source file and invalidate changed/deleted resources and contradictory references. No private account numbers, real avatar hashes, images, or machine-specific paths are included. Work happens off the UI and UIA threads. Scan is bounded and fails closed on excessive entries.
- Research lead (not verified on this machine): https://weq-devs.github.io/WeqDocs/develop/principles/avatar-hash.html describes triple-MD5 of internal NT UID with concatenated UID between rounds. Numeric UIN is not a substitute for a verified UID. No credential access or login database decryption. Mac QQ NT data may be under ~/Library/Containers/com.tencent.qq/Data/Library/Application Support/QQ/nt_qq_* or nt_qq; Mac source adapter and live tests are still pending, not claimed implemented.
- Add synthetic tests for extensionless decode, resource pairing, circular scaling, duplicate/ambiguous rejection, custom root, offline match, identity isolation, corrupt input and invalidation; keep prior native split tests and full release gates. Real sample calibration and user-side cache discovery remain unverified.


## v1.4.0-preview.16 — native avatar source diagnostics and WeChat adapter
- User verified a manually selected native QQ large image is immediately sharp. Retain that per-account explicitly selected image as a candidate in automatic account mode only when a fresh live reference agrees; discard the candidate on observed account change. Do not relax ambiguous automatic resource matching indiscriminately.
- Record local-only source decisions, dimensions, scan counts and match scores in %LOCALAPPDATA%/FocusWindow/qq-avatar-diagnostic.log, without account numbers, image content, paths or resource IDs. This distinguishes a failed native scan from a low-resolution fallback.
- WeChat Windows: independently discover xwechat_files / WeChat Files (including redirected Documents, explicit workspace.wechat_data_root and environment override), scan only bounded plain avatar directories (temp/head_image, head_imgs, head_image, FileStorage/HeadImg), compare to a fresh own-window sample, reject visually ambiguous candidates, retain higher-resolution matching source. No database or credential access. Work off UI and UIA threads. Actual cache layout and real reference match remain unverified. Keep manual local avatar selection and existing screenshot fallback.
- Windows-specific implementation; macOS build and version synchronized without claiming equivalent source adapters. Keep all existing tests, add WeChat matching test, and preserve full release gate.


## v1.4.0-preview.17 — settings work-area fitting
- Fit the Windows settings dialog to its monitor's rcWork with an eight-pixel margin; refit after a DPI change or moving between monitors. When the available height is less than 750 DIP, scroll the clipped body with wheel or keyboard while preserving the title, close button, Exit and Done buttons. Hit testing uses the same content offset. Add negative-coordinate, 150% scaling and footer-access regression coverage. Correct displaced download progress coordinates. Existing updater behavior and avatar logic are unchanged.
- Mac build and version remain synchronized; Windows layout needs real-device acceptance, particularly third-party taskbars that do not reserve work area.
