#include "cpu_worker.h"

#include <cerrno>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <spawn.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>
#include <utility>

#include <fcitx-utils/misc.h>
#include <json-c/json.h>

extern char **environ;

namespace chime {
namespace {

constexpr size_t maxLine = 1024 * 1024;
const auto readEvents = fcitx::IOEventFlags(fcitx::IOEventFlag::In) |
                        fcitx::IOEventFlag::Hup | fcitx::IOEventFlag::Err;

// Only an installed addon should discover the per-user systemd endpoint.
// Tests and explicit helper overrides must never enter the live service.
fcitx::UnixFD userSocket() {
    const char *dir = std::getenv("XDG_RUNTIME_DIR");
    if (std::getenv("CHIME_CPU_WORKER") || !dir || dir[0] != '/')
        return {};
    struct stat st{};
    if (lstat(dir, &st) || !S_ISDIR(st.st_mode) || st.st_uid != geteuid() ||
        (st.st_mode & 0077))
        return {};
    const std::string name = std::string(dir) + "/chime-cpu.sock";
    sockaddr_un addr{};
    addr.sun_family = AF_UNIX;
    if (name.size() >= sizeof(addr.sun_path) || lstat(name.c_str(), &st) ||
        !S_ISSOCK(st.st_mode) || st.st_uid != geteuid() || (st.st_mode & 0077))
        return {};
    std::memcpy(addr.sun_path, name.c_str(), name.size() + 1);
    auto fd = fcitx::UnixFD::own(
        socket(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0));
    if (!fd.isValid() ||
        connect(fd.fd(), reinterpret_cast<sockaddr *>(&addr), sizeof(addr)))
        return {};
    ucred peer{};
    socklen_t size = sizeof(peer);
    if (getsockopt(fd.fd(), SOL_SOCKET, SO_PEERCRED, &peer, &size) ||
        peer.uid != geteuid())
        return {};
    return fd;
}
} // namespace

CpuWorker::CpuWorker(fcitx::EventLoop &loop, const char *path, Reply reply,
                     std::function<void()> disconnected)
    : loop_(loop), path_(path ? path : ""), reply_(std::move(reply)),
      disconnected_(std::move(disconnected)) {
    ensureConnected();
}

bool CpuWorker::ensureConnected() {
    if (available())
        return true;
    const auto now = fcitx::now(CLOCK_MONOTONIC);
    if (path_.empty() || now < retryAt_)
        return false;
    retryAt_ = now + 3000000;
    launch();
    return available();
}

bool CpuWorker::watch(int fd) {
    try {
        event_ = loop_.addIOEvent(
            fd, readEvents, [this](auto *, int, auto) { return ready(); });
        return true;
    } catch (const fcitx::EventLoopException &) {
        return false;
    }
}

void CpuWorker::launch() {
    if (auto service = userSocket(); service.isValid()) {
        if (watch(service.fd()))
            socket_ = std::move(service);
        return;
    }
    const char *path = path_.c_str();
    int fds[2];
    if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, fds) < 0)
        return;
    auto parent = fcitx::UnixFD::own(fds[0]);
    auto child = fcitx::UnixFD::own(fds[1]);
    if (fcntl(parent.fd(), F_SETFL, O_NONBLOCK) < 0)
        return;
    // Keep the source distinct from stdin and stdout, even if Fcitx inherited
    // either descriptor closed.
    if (child.fd() <= STDERR_FILENO) {
        const int fd = fcntl(child.fd(), F_DUPFD_CLOEXEC, STDERR_FILENO + 1);
        if (fd < 0)
            return;
        child.give(fd);
    }

    posix_spawn_file_actions_t actions;
    if (posix_spawn_file_actions_init(&actions))
        return;
    const fcitx::ScopeExit destroyActions(
        [&actions] { posix_spawn_file_actions_destroy(&actions); });
    if (posix_spawn_file_actions_adddup2(&actions, child.fd(), STDIN_FILENO) ||
        posix_spawn_file_actions_adddup2(&actions, child.fd(), STDOUT_FILENO))
        return;

    if (!watch(parent.fd()))
        return;
    char *argv[] = {const_cast<char *>(path), nullptr};
    // Fcitx reaps child processes. Closing our endpoint signals EOF to the
    // worker, including when the addon is unloaded.
    pid_t pid;
    if (posix_spawn(&pid, path, &actions, nullptr, argv, environ)) {
        event_.reset();
        return;
    }
    socket_ = std::move(parent);
}

void CpuWorker::submit(uint64_t id, const char *request) {
    if (!available())
        return;
    queued_ = "{\"id\":" + std::to_string(id) +
              ",\"request\":" + (request ? request : "null") + "}\n";
    if (queued_.size() > maxLine || !flush())
        disconnect();
}

void CpuWorker::expedite(uint64_t id) {
    // Never displace an unsent decode with its own wakeup. If the socket is
    // back-pressured, keep the original request and let the timer bound Space.
    if (queued_.empty() && sending_.empty())
        submit(id, "\"expedite\"");
}

bool CpuWorker::flush() {
    // A partially written line must finish. Replace an unsent line with the
    // newest generation whenever the worker socket is back-pressured.
    while (!queued_.empty() || !sending_.empty()) {
        if (!sent_ && !queued_.empty())
            sending_ = std::exchange(queued_, {});
        iovec chunk{sending_.data() + sent_, sending_.size() - sent_};
        msghdr message{};
        message.msg_iov = &chunk;
        message.msg_iovlen = 1;
        const auto count = sendmsg(socket_.fd(), &message, MSG_NOSIGNAL);
        if (count < 0 && errno == EINTR)
            continue;
        if (count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            return watchWritable(true);
        }
        if (count <= 0)
            return false;
        sent_ += static_cast<size_t>(count);
        if (sent_ == sending_.size()) {
            sent_ = 0;
            sending_.clear();
        }
    }
    return watchWritable(false);
}

bool CpuWorker::watchWritable(bool writable) {
    if (writable != watchingWritable_) {
        auto events = readEvents;
        if (writable)
            events |= fcitx::IOEventFlag::Out;
        try {
            event_->setEvents(events);
        } catch (const fcitx::EventLoopException &) {
            return false;
        }
        watchingWritable_ = writable;
    }
    return true;
}

bool CpuWorker::readReplies() {
    char buffer[8192];
    // Bound the amount of I/O done in one event-loop turn.
    const auto count = read(socket_.fd(), buffer, sizeof(buffer));
    if (count < 0 &&
        (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR))
        return true;
    if (count <= 0)
        return false;
    received_.append(buffer, static_cast<size_t>(count));

    size_t begin = 0;
    for (auto end = received_.find('\n', begin); end != std::string::npos;
         end = received_.find('\n', begin)) {
        if (end - begin > maxLine)
            return false;
        const std::unique_ptr<json_object, decltype(&json_object_put)> envelope(
            json_tokener_parse(received_.substr(begin, end - begin).c_str()),
            json_object_put);
        begin = end + 1;
        auto *id = json_object_object_get(envelope.get(), "id");
        auto *result = json_object_object_get(envelope.get(), "result");
        if (json_object_is_type(id, json_type_int) &&
            json_object_is_type(result, json_type_object)) {
            reply_(
                json_object_get_uint64(id),
                json_object_to_json_string_ext(result, JSON_C_TO_STRING_PLAIN));
            if (!available())
                return false;
        }
    }
    received_.erase(0, begin);
    return received_.size() <= maxLine;
}

bool CpuWorker::ready() {
    if (!readReplies() || !flush()) {
        disconnect();
        return false;
    }
    return true;
}

void CpuWorker::disconnect() {
    if (!available())
        return;
    try {
        event_->setEnabled(false);
    } catch (const fcitx::EventLoopException &) {
        // The event loop may already be shutting down.
    }
    socket_.reset();
    retryAt_ = fcitx::now(CLOCK_MONOTONIC) + 3000000;
    sent_ = 0;
    watchingWritable_ = false;
    received_.clear();
    sending_.clear();
    queued_.clear();
    disconnected_();
}

} // namespace chime
