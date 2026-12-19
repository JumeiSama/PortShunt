// C++14。使用系统提供的审计令牌绑定实际连接方，避免先查 PID 再查路径时发生 PID 复用。
// 当前发行版是本地签名，不能只比较容易仿造的 bundle ID。服务与桌面应用使用同一份
// 可执行文件，比较运行中代码的签名摘要；升级导致摘要变化时需要显式更新已安装的副本。
#include <Security/Security.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

namespace {
template <typename T> struct Owned {
    T ref = nullptr;
    ~Owned() { if (ref) CFRelease(ref); }
    Owned() = default;
    Owned(const Owned&) = delete;
    Owned& operator=(const Owned&) = delete;
};
}

// 对运行中的应用做动态检查，拒绝签名已经失效的进程申请安装。
extern "C" bool portshunt_verify_self() {
    Owned<SecCodeRef> self;
    return !SecCodeCopySelf(kSecCSDefaultFlags, &self.ref) &&
           !SecCodeCheckValidity(self.ref, kSecCSDefaultFlags, nullptr);
}

extern "C" bool portshunt_verify_peer(int fd, uid_t owner) {
    uid_t uid;
    gid_t gid;
    audit_token_t token{};
    socklen_t length = sizeof(token);
    if (getpeereid(fd, &uid, &gid) || uid != owner ||
        getsockopt(fd, SOL_LOCAL, LOCAL_PEERTOKEN, &token, &length) ||
        length != sizeof(token)) return false;

    Owned<CFDataRef> data;
    data.ref = CFDataCreate(nullptr, reinterpret_cast<const UInt8*>(&token), sizeof(token));
    if (!data.ref) return false;
    const void* keys[] = { kSecGuestAttributeAudit };
    const void* values[] = { data.ref };
    Owned<CFDictionaryRef> attributes, ownInfo, peerInfo;
    attributes.ref = CFDictionaryCreate(nullptr, keys, values, 1,
        &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    Owned<SecCodeRef> self, peer;
    if (!attributes.ref || SecCodeCopySelf(kSecCSDefaultFlags, &self.ref) ||
        SecCodeCopyGuestWithAttributes(nullptr, attributes.ref, kSecCSDefaultFlags, &peer.ref) ||
        SecCodeCheckValidity(peer.ref, kSecCSDefaultFlags, nullptr) ||
        SecCodeCopySigningInformation(self.ref, kSecCSDefaultFlags, &ownInfo.ref) ||
        SecCodeCopySigningInformation(peer.ref, kSecCSDefaultFlags, &peerInfo.ref)) return false;
    const auto ours = CFDictionaryGetValue(ownInfo.ref, kSecCodeInfoUnique);
    const auto theirs = CFDictionaryGetValue(peerInfo.ref, kSecCodeInfoUnique);
    return ours && theirs && CFEqual(ours, theirs);
}
