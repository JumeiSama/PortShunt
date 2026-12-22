// C++14。主窗口只读取自己的资源。进程列表只接收后端从本地进程表取得的路径。
// 使用 32 位 DIB 在内存中绘制，避免创建窗口或把图标写到临时目录。
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shellapi.h>
#include <string>
#include <cstring>

namespace {
// 主窗口的两个图标由 Win32 借用到下次替换或窗口销毁。只释放自己从资源
// 加载的句柄，WM_SETICON 返回的旧句柄可能仍由窗口框架持有。
struct WindowIcon {
    HICON owned = nullptr;
    ~WindowIcon() { if (owned) DestroyIcon(owned); }

    void update(HWND window, WORD resource, WPARAM kind, int pixels) {
        // 从 EXE 内与桌面快捷方式相同的 ICO 组按 DPI 选择图层，保留原始透明通道。
        // 不用 LR_SHARED，避免另一种尺寸命中同一资源 ID 的共享缓存。
        auto icon = static_cast<HICON>(LoadImageW(GetModuleHandleW(nullptr),
            MAKEINTRESOURCEW(resource), IMAGE_ICON, pixels, pixels, LR_DEFAULTCOLOR));
        if (!icon) return; // 资源读取失败时保留框架现有图标，窗口仍然可用。
        SendMessageW(window, WM_SETICON, kind, reinterpret_cast<LPARAM>(icon));
        if (owned) DestroyIcon(owned);
        owned = icon;
    }
};
}

// 只从主线程为唯一的主窗口调用。窗口小图和任务栏大图是两个独立的槽位，
// 显式传入两种尺寸可避免 Windows 从小图放大或回退到窗口类的默认图。
extern "C" void portshunt_window_icons(HWND window, WORD resource, int smallPixels, int largePixels) {
    static WindowIcon title, taskbar;
    title.update(window, resource, ICON_SMALL, smallPixels);
    taskbar.update(window, resource, ICON_BIG, largePixels);
}

// 用户界面语言与数字、日期的地区格式可以不同，按显示语言匹配所有中文子语言。
extern "C" bool portshunt_prefers_chinese() {
    return PRIMARYLANGID(GetUserDefaultUILanguage()) == LANG_CHINESE;
}

extern "C" bool portshunt_icon(const char *path, unsigned char *rgba) {
    const int len = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, nullptr, 0);
    if (len < 4) return false;
    std::wstring file(len, L'\0');
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, &file[0], len)) return false;
    // 不解析网络共享，避免仅为绘制图标访问远端。
    if (file[1] != L':' || GetDriveTypeW(file.substr(0, 3).c_str()) != DRIVE_FIXED) return false;
    HICON icon = nullptr;
    if (ExtractIconExW(file.c_str(), 0, &icon, nullptr, 1) != 1 || !icon) return false;
    BITMAPINFO info = {};
    info.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    info.bmiHeader.biWidth = 32;
    info.bmiHeader.biHeight = -32;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    HDC dc = CreateCompatibleDC(nullptr);
    void *pixels = nullptr;
    HBITMAP bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &pixels, nullptr, 0);
    bool ok = false;
    if (dc && bmp && pixels) {
        HGDIOBJ old = SelectObject(dc, bmp);
        std::memset(pixels, 0, 4096);
        if (DrawIconEx(dc, 0, 0, icon, 32, 32, 0, nullptr, DI_NORMAL)) {
            GdiFlush();
            auto *bgra = static_cast<unsigned char *>(pixels);
            for (int i = 0; i < 4096; i += 4) {
                rgba[i] = bgra[i+2];
                rgba[i+1] = bgra[i+1];
                rgba[i+2] = bgra[i];
                rgba[i+3] = bgra[i+3];
                if (rgba[i+3]) ok = true;
            }
        }
        SelectObject(dc, old);
    }
    if (bmp) DeleteObject(bmp);
    if (dc) DeleteDC(dc);
    DestroyIcon(icon);
    return ok;
}
