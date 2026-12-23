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
#include <cstring>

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

// C++14。首页需要知道每个候选接口实际能否出网、Windows 会使用哪个源地址。
// 0 表示已断开，1 仅供手选，2 为无网关的本地物理网络，3 和 4 均有活动默认路由。
// 不用名称猜测网卡类型，用户重命名或 Hyper-V 接管了真实网卡时仍以系统路由为准。
extern "C" DWORD portshunt_lan_v4(const WCHAR *alias, DWORD *source, ULONGLONG *cost) noexcept {
    NET_LUID luid = {};
    if (ConvertInterfaceAliasToLuid(alias, &luid) != NO_ERROR) return 1;
    MIB_IPINTERFACE_ROW link = {};
    link.Family = AF_INET;
    link.InterfaceLuid = luid;
    if (GetIpInterfaceEntry(&link) != NO_ERROR) return 1;
    if (!link.Connected || luid.Info.IfType == IF_TYPE_SOFTWARE_LOOPBACK ||
        luid.Info.IfType == IF_TYPE_TUNNEL) return 0;

    // 按接口查询保留的文档地址，仅查系统路由表，不发送网络包。只接受 /0，
    // 防止 TUN 的两个 /1 或 VPN 的特定网段覆盖 Wi-Fi / 有线网的实际出口。
    SOCKADDR_INET destination = {}, local = {};
    destination.Ipv4.sin_family = AF_INET;
    const unsigned char target[] = {192, 0, 2, 1};
    std::memcpy(&destination.Ipv4.sin_addr, target, sizeof(target));
    MIB_IPFORWARD_ROW2 route = {};
    if (!link.DisableDefaultRoutes &&
        GetBestRoute2(&luid, 0, nullptr, &destination, 0, &route, &local) == NO_ERROR &&
        route.DestinationPrefix.PrefixLength == 0 && !route.Loopback &&
        (route.Immortal || route.ValidLifetime) && local.si_family == AF_INET) {
        // 单块网卡可以有多个 IP。保留网络字节序回传，避免按 IPv4 字典序猜测主地址。
        *source = local.Ipv4.sin_addr.s_addr;
        *cost = static_cast<ULONGLONG>(route.Metric) + link.Metric;
        // 多块网卡代价相同时，让 Windows 决定首选出口。仅用它打破同分，
        // 这样 VPN 接管的 /1 路由就不会让下方的物理网卡失去推荐资格。
        DWORD best = 0;
        return GetBestInterface(destination.Ipv4.sin_addr.s_addr, &best) == NO_ERROR &&
               best == route.InterfaceIndex ? 4 : 3;
    }
    MIB_IF_ROW2 adapter = {};
    adapter.InterfaceLuid = luid;
    return GetIfEntry2(&adapter) == NO_ERROR &&
           adapter.InterfaceAndOperStatusFlags.HardwareInterface ? 2 : 1;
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
