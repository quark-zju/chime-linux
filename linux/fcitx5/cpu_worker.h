#pragma once

#include <cstdint>
#include <functional>
#include <memory>
#include <string>

#include <fcitx-utils/event.h>
#include <fcitx-utils/unixfd.h>

namespace chime {

class CpuWorker {
  public:
    using Reply = std::function<void(uint64_t, const char *)>;

    CpuWorker(fcitx::EventLoop &loop, const char *path, Reply reply,
              std::function<void()> disconnected);
    bool ensureConnected();
    void expedite(uint64_t id);
    bool available() const { return socket_.isValid(); }
    void submit(uint64_t id, const char *request);

  private:
    void launch();
    bool watch(int fd);
    bool ready();
    bool readReplies();
    bool flush();
    bool watchWritable(bool writable);
    void disconnect();

    fcitx::EventLoop &loop_;
    std::string path_;
    uint64_t retryAt_ = 0;
    Reply reply_;
    std::function<void()> disconnected_;
    fcitx::UnixFD socket_;
    std::unique_ptr<fcitx::EventSourceIO> event_;
    std::string received_, sending_, queued_;
    size_t sent_ = 0;
    bool watchingWritable_ = false;
};

} // namespace chime
