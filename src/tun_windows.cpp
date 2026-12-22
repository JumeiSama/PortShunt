// C++14。路由查询只读 Windows 的 IP Helper 数据，不发探测包、不启动外部命令。
// 系统 SDK 提供各结构的对齐和联合体布局，Rust 侧只交换 IPv4 的 4 个字节、UTF-16
// 缓冲区和进程句柄，x64 与 ARM64 均不依赖手写的结构偏移和终端代码页。
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0601
#endif
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <iphlpapi.h>
#include <netioapi.h>
#include <objbase.h>
#include <shellapi.h>

namespace {
// GetIpForwardTable2 的结果必须由 IP Helper 释放，不可通过 delete / free 回收。
// 表只属于本次查询，系统切换网络后重新读取，不缓存容易复用的接口序号。
struct RouteTable final {
    PMIB_IPFORWARD_TABLE2 rows = nullptr;
    RouteTable() = default;
    RouteTable(const RouteTable &) = delete;
    RouteTable &operator=(const RouteTable &) = delete;
    ~RouteTable() {
        if (rows) FreeMibTable(rows);
    }
};
} // namespace

// 查询 Windows 实际选择的最优 IPv4 路由。禁止手动挑选第一个前缀匹配项，
// 否则两个半区的路由被 VPN 接管时会把默认物理接口误报为有效路径。
extern "C" DWORD portshunt_route_v4(DWORD target, WCHAR *alias, DWORD length) noexcept {
    DWORD index = 0;
    DWORD status = GetBestInterface(target, &index);
    if (status != NO_ERROR) return status;
    NET_LUID luid = {};
    status = ConvertInterfaceIndexToLuid(index, &luid);
    if (status != NO_ERROR) return status;
    return ConvertInterfaceLuidToAlias(&luid, alias, length);
}

// TUN 已接管时最优路由应该命中 PortShunt。要找普通内核应绑定的物理出口，
// 只从当前生效的 IPv4 缺省路由中选择，不能沿用未接管时的接口或挑选任意活动网卡。
extern "C" DWORD portshunt_default_v4(WCHAR *alias, DWORD length) noexcept {
    RouteTable routes;
    const DWORD status = GetIpForwardTable2(AF_INET, &routes.rows);
    if (status != NO_ERROR) return status;
    const MIB_IPFORWARD_ROW2 *best = nullptr;
    ULONGLONG bestCost = 0;
    for (ULONG i = 0; i < routes.rows->NumEntries; ++i) {
        const auto &row = routes.rows->Table[i];
        const auto &dest = row.DestinationPrefix;
        if (dest.Prefix.si_family != AF_INET || dest.PrefixLength != 0 ||
            dest.Prefix.Ipv4.sin_addr.s_addr != 0 || row.Loopback ||
            (!row.Immortal && row.ValidLifetime == 0)) continue;

        MIB_IPINTERFACE_ROW link = {};
        link.Family = AF_INET;
        link.InterfaceLuid = row.InterfaceLuid;
        if (GetIpInterfaceEntry(&link) != NO_ERROR || !link.Connected ||
            link.DisableDefaultRoutes) continue;
        WCHAR name[IF_MAX_STRING_SIZE + 1] = {};
        if (ConvertInterfaceLuidToAlias(&row.InterfaceLuid, name, IF_MAX_STRING_SIZE + 1) != NO_ERROR ||
            CompareStringOrdinal(name, -1, L"PortShunt", -1, TRUE) == CSTR_EQUAL) continue;

        // Windows 的路由度量值不含接口自身的代价。使用 64 位相加避免溢出；
        // 相同代价时以接口序号打破平局，避免仅因 API 枚举次序改变而反复重绑。
        const auto cost = static_cast<ULONGLONG>(row.Metric) + link.Metric;
        if (!best || cost < bestCost || (cost == bestCost && row.InterfaceIndex < best->InterfaceIndex)) {
            best = &row;
            bestCost = cost;
        }
    }
    if (!best || best->InterfaceLuid.Info.IfType == IF_TYPE_SOFTWARE_LOOPBACK ||
        best->InterfaceLuid.Info.IfType == IF_TYPE_TUNNEL) return ERROR_NOT_FOUND;
    return ConvertInterfaceLuidToAlias(&best->InterfaceLuid, alias, length);
}

// 只允许重新启动本进程对应的二进制文件。参数由 Rust 用本机监听端口和一次性标识生成。
// runas 仍由系统确认权限；使用 ShellExecuteExW 可避免启动 PowerShell、加载脚本
// 和经过另一层命令行解释。此函数由专属线程调用，故 COM 的初始化和释放成对执行。
extern "C" HANDLE portshunt_authorize_tun(const WCHAR *arguments) noexcept {
    WCHAR executable[32768] = {};
    const DWORD n = GetModuleFileNameW(nullptr, executable, 32768);
    if (n == 0 || n >= 32768) return nullptr;
    const HRESULT hr = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    if (FAILED(hr)) return nullptr;
    SHELLEXECUTEINFOW run = {};
    run.cbSize = sizeof(run);
    run.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    run.lpVerb = L"runas";
    run.lpFile = executable;
    run.lpParameters = arguments;
    run.nShow = SW_HIDE;
    const BOOL launched = ShellExecuteExW(&run);
    CoUninitialize();
    // 所有权交给 Rust 的 OwnedHandle，取消 UAC 或启动失败不会产生有效句柄。
    return launched ? run.hProcess : nullptr;
}
