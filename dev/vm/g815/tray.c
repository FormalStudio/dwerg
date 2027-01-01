#include <windows.h>
#include <shellapi.h>
#include <stdio.h>
static LRESULT CALLBACK proc(HWND w, UINT m, WPARAM a, LPARAM b) {
    if (m == WM_APP) {
        if (b == WM_LBUTTONDOWN || b == WM_RBUTTONDOWN || b == WM_LBUTTONUP || b == WM_RBUTTONUP) { printf("tray %x\n", (unsigned)b); fflush(stdout); }
        if (b == WM_RBUTTONUP) {
            POINT p; GetCursorPos(&p); HMENU menu = CreatePopupMenu();
            AppendMenuA(menu, MF_STRING, 1, "First entry of the tray"); AppendMenuA(menu, MF_STRING, 2, "Quit");
            SetForegroundWindow(w); int c = TrackPopupMenu(menu, TPM_RETURNCMD, p.x, p.y, 0, w, NULL);
            printf("menu %d\n", c); fflush(stdout); if (c == 2) PostQuitMessage(0);
        }
        return 0;
    }
    return DefWindowProcA(w, m, a, b);
}
int WINAPI WinMain(HINSTANCE h, HINSTANCE p, LPSTR c, int s) {
    WNDCLASSA k = {0}; k.lpfnWndProc = proc; k.hInstance = h; k.lpszClassName = "passtray"; RegisterClassA(&k);
    HWND w = CreateWindowA("passtray", "Tray test", WS_OVERLAPPEDWINDOW, 100, 100, 300, 200, 0, 0, h, 0);
    NOTIFYICONDATAA n = {0}; n.cbSize = sizeof n; n.hWnd = w; n.uID = 1; n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    n.uCallbackMessage = WM_APP; n.hIcon = LoadIconA(0, (LPCSTR)IDI_WARNING); lstrcpyA(n.szTip, "A tray icon of Wine");
    printf("added %d\n", Shell_NotifyIconA(NIM_ADD, &n)); fflush(stdout);
    MSG m; while (GetMessageA(&m, 0, 0, 0) > 0) { TranslateMessage(&m); DispatchMessageA(&m); }
    Shell_NotifyIconA(NIM_DELETE, &n); return 0;
}
