// C++14。直接包含 macOS SDK 的结构声明，让编译器处理不同 SDK 的字段对齐。
// 部分系统的 pcblist 只返回调用进程自己的套接字，因而无法识别浏览器等外部应用。
// libproc 能查询当前权限可见的套接字，不需要调用 shell 或为系统代理额外申请授权。
#include <libproc.h>
#include <netinet/in.h>
#include <algorithm>
#include <cstdint>
#include <memory>
#include <cstring>

using Visitor = void (*)(void *, const uint8_t *, uint16_t, uint16_t, uint32_t);

// 回调只在函数返回前同步使用。仅传本地地址、两端端口和 PID，不读取连接内容。
extern "C" void portshunt_socket_owners(bool udp, void *context, Visitor visit) noexcept {
    const int count = proc_listallpids(nullptr, 0);
    if (count <= 0 || count > 100000) return;
    // 预留少量位置容纳两次调用之间启动的进程。分配失败跳过本轮，不能影响正常转发。
    const int capacity = count + 64;
    std::unique_ptr<int[]> pids(new (std::nothrow) int[capacity]);
    if (!pids) return;
    const int n = proc_listallpids(pids.get(), capacity * sizeof(int));
    std::unique_ptr<proc_fdinfo[]> fds;
    int room = 0;
    for (int i = 0; i < std::min(n, capacity); ++i) {
        const int pid = pids[i];
        if (pid <= 0) continue;
        // 按进程复用文件描述符缓冲区。进程退出或权限受限时继续处理其他应用。
        const int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, nullptr, 0);
        if (bytes <= 0 || bytes > 8 * 1024 * 1024) continue;
        if (room < bytes) {
            room = bytes + 64 * sizeof(proc_fdinfo);
            fds.reset(new (std::nothrow) proc_fdinfo[room / sizeof(proc_fdinfo)]);
            if (!fds) return;
        }
        const int used = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds.get(), room);
        if (used <= 0 || used > room) continue;
        for (size_t j = 0; j < used / sizeof(proc_fdinfo); ++j) {
            if (fds[j].proc_fdtype != PROX_FDTYPE_SOCKET) continue;
            socket_fdinfo info{};
            if (proc_pidfdinfo(pid, fds[j].proc_fd, PROC_PIDFDSOCKETINFO,
                               &info, sizeof(info)) != sizeof(info)) continue;
            const auto &s = info.psi;
            if (s.soi_family != AF_INET && s.soi_family != AF_INET6) continue;
            if (udp ? (s.soi_kind != SOCKINFO_IN || s.soi_protocol != IPPROTO_UDP)
                    : (s.soi_kind != SOCKINFO_TCP)) continue;
            const auto &ip = udp ? s.soi_proto.pri_in : s.soi_proto.pri_tcp.tcpsi_ini;
            if (!ip.insi_lport || (!udp && !ip.insi_fport)) continue;
            // SDK 以 16 字节联合体存放两种地址。显式转换为 IPv4 映射格式，Rust 端统一还原。
            in6_addr addr{};
            if (ip.insi_vflag & INI_IPV4) {
                addr.s6_addr[10] = addr.s6_addr[11] = 0xff;
                std::memcpy(addr.s6_addr + 12, &ip.insi_laddr.ina_46.i46a_addr4, 4);
            } else if (ip.insi_vflag & INI_IPV6) {
                addr = ip.insi_laddr.ina_6;
            } else continue;
            visit(context, addr.s6_addr, ntohs(ip.insi_lport), ntohs(ip.insi_fport), pid);
        }
    }
}
