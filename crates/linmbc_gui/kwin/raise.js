// LinMBC: bring the open LinMBC window to the front. Loaded by the window through
// org.kde.KWin /Scripting.loadScript when a second launch (the tray's "Open", the
// applications menu) asks for it: under Wayland a window cannot take the focus
// itself, KWin can give it.

for (const window of workspace.windowList()) {
    if (window.resourceClass === "linmbc" && window.normalWindow) {
        window.minimized = false;
        workspace.activeWindow = window;
        break;
    }
}
