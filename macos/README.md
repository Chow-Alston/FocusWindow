# FocusWindow macOS x86_64 — early platform port

Native Swift/AppKit, macOS 14+, intended for macOS 15 x86_64. This is **native window arrangement**, not foreign NSWindow embedding: macOS public AX APIs do not provide the Win32 SetParent equivalent. No screenshot mirror, no browser, no injection or private WindowServer APIs. Third-party title bars remain; no exact Windows animation parity.

1. Unzip FocusWindow.app to Applications. The CI build is ad-hoc signed, not notarized. Do not disable Gatekeeper globally. If blocked, inspect the source and use macOS's per-app Open Anyway control only if you trust the binary.
2. Give FocusWindow Accessibility permission in System Settings > Privacy & Security. No Screen Recording permission is needed. First launch never starts third-party clients automatically.
3. Click WeChat / QQ / ChatGPT to start or arrange their installed native windows. QQ new launches always pass --disable-gpu. ChatGPT new launches pass --use-gl=angle --use-angle=swiftshader --disable-gpu-compositing, an experimental software rendering profile, not validated on the user's machine. Do not auto-restart already running apps or silently launch without flags. The client may ignore unsupported flags. If already running, quit normally yourself and launch via FocusWindow to ensure flags are supplied.
4. Split arms without altering current content, priority WeChat > QQ > ChatGPT; swap, minimize on second click, restore original geometry on normal exit. Apps that reject AX position/size/minimize report limitations. Login-to-main replacement is polled by AX window validity.
5. Settings save independent app startup choices. ChatGPT fresh launch checks real HTTPS, optionally launches installed Clash Verge independently, never modifies proxy settings.

Current scope: one AX window per platform. Multi-account identity, exact avatar, unread badges, two QQ accounts, native Windows-style icon crossfade and full embedding are not ported. SwiftShader compatibility and AX permissions/window sizes require physical testing. No claim of support for modified OS kernels or third-party clients. Both platform CI jobs share Cargo.toml version. macOS build does not alter Windows implementation.

Sidebar: drag any application button or use its right-click Up/Down menu to change order, independently of its launch state. Order persists in UserDefaults. Current macOS build still manages at most one window per platform.
