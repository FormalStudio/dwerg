/* The same game for Windows. It is fullscreen as most are there: a window without a border as large as its monitor. */
#include <stdio.h>
#include <windows.h>

static RECT before;
static BOOL full;

static void fill(HWND window) {
    MONITORINFO info = {.cbSize = sizeof info};
    GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY), &info);
    if (!full) GetWindowRect(window, &before);
    RECT to = full ? before : info.rcMonitor;
    full = !full;
    SetWindowLongW(window, GWL_STYLE, WS_VISIBLE | (full ? WS_POPUP : WS_OVERLAPPEDWINDOW));
    SetWindowPos(window, HWND_TOP, to.left, to.top, to.right - to.left, to.bottom - to.top, SWP_FRAMECHANGED);
}

static void paint(HWND window) {
    static int was_width, was_height;
    static DWORD *pixels;
    RECT size;
    GetClientRect(window, &size);
    int width = size.right, height = size.bottom;
    PAINTSTRUCT part;
    HDC to = BeginPaint(window, &part);
    if (width > 0 && height > 0) {
        pixels = realloc(pixels, (size_t)width * height * 4);
        for (int i = 0; i < width * height; i++) pixels[i] = (i % width + i / width) % 2 ? 0xffffff : 0;
        BITMAPINFO info = {{sizeof info.bmiHeader, width, -height, 1, 32, BI_RGB}};
        SetDIBitsToDevice(to, 0, 0, width, height, 0, 0, 0, height, pixels, &info, DIB_RGB_COLORS);
    }
    EndPaint(window, &part);
    if (width != was_width || height != was_height) printf("draws %dx%d\n", was_width = width, was_height = height);
    fflush(stdout);
}

static LRESULT CALLBACK hears(HWND window, UINT what, WPARAM one, LPARAM other) {
    switch (what) {
    case WM_KEYDOWN:
        if (one == 'F' && !(other & 1 << 30)) fill(window);
        return 0;
    case WM_SIZE: InvalidateRect(window, NULL, FALSE); return 0;
    case WM_ERASEBKGND: return 1;
    case WM_PAINT: paint(window); return 0;
    case WM_DESTROY: PostQuitMessage(0); return 0;
    }
    return DefWindowProcW(window, what, one, other);
}

int WINAPI WinMain(HINSTANCE own, HINSTANCE none, char *arguments, int show) {
    WNDCLASSW class = {.lpfnWndProc = hears, .hInstance = own, .lpszClassName = L"game"};
    RegisterClassW(&class);
    HWND window = CreateWindowW(L"game", L"ready", WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, 320, 240, NULL, NULL, own, NULL);
    if (*arguments) fill(window);
    ShowWindow(window, SW_SHOW);
    MSG message;
    while (GetMessageW(&message, NULL, 0, 0) > 0) {
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    return 0;
}
