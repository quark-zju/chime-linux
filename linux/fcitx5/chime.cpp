#include "chime_ffi.h"

#ifdef CHIME_CPU
#include "cpu_worker.h"
#include <charconv>
#include <cstdio>
#include <fcntl.h>
#include <unistd.h>
#endif

#include <algorithm>
#include <cerrno>
#include <cstdlib>
#include <dlfcn.h>
#include <filesystem>
#include <functional>
#include <memory>
#include <string>
#include <string_view>
#include <sys/stat.h>
#include <utility>
#include <vector>

#include <fcitx-utils/key.h>
#include <fcitx-utils/utf8.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputcontextmanager.h>
#include <fcitx/inputcontextproperty.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/surroundingtext.h>
#include <json-c/json.h>

namespace {

// Resolve installed resources relative to the module, also under DESTDIR.
// Explicit test overrides never depend on the running desktop's installation.
std::string installedPath(const char *variable, const char *relative) {
    if (const char *value = std::getenv(variable))
        return value;
    Dl_info info{};
    static const int anchor = 0;
    if (!dladdr(&anchor, &info) || !info.dli_fname)
        return {};
    const std::filesystem::path addon(info.dli_fname);
    if (!addon.is_absolute() || addon.parent_path().filename() != "fcitx5")
        return {};
    return addon.parent_path().parent_path().parent_path() / relative;
}

// Keep Core's single support directory for config.toml, learning and
// dictionaries.
std::string userDirectory() {
    if (const char *overrideDir = std::getenv("CHIME_DATA_DIR"))
        return overrideDir;
    const auto *data = std::getenv("XDG_DATA_HOME");
    const auto *home = std::getenv("HOME");
    std::filesystem::path base;
    if (data && *data == '/')
        base = data;
    else if (home && *home == '/')
        base = std::filesystem::path(home) / ".local/share";
    else
        return {};
    std::error_code error;
    std::filesystem::create_directories(base, error);
    const auto dir = base / "chime";
    if (error || (mkdir(dir.c_str(), 0700) != 0 && errno != EEXIST))
        return {};
    return dir;
}

#ifdef CHIME_CPU
// Keep only the candidate visible at Space. Never replay into another field.
void saveRecovery(const std::string &text) {
    const auto *runtime = std::getenv("XDG_RUNTIME_DIR");
    struct stat st{};
    if (text.empty() || !runtime || runtime[0] != '/' || lstat(runtime, &st) ||
        !S_ISDIR(st.st_mode) || st.st_uid != geteuid() || (st.st_mode & 0077))
        return;
    const auto target = std::string(runtime) + "/chime-recovery.txt";
    auto temporary = target + ".XXXXXX";
    const int fd = mkostemp(temporary.data(), O_CLOEXEC);
    if (fd < 0)
        return;
    const auto written = write(fd, text.data(), text.size());
    if (close(fd) || written != static_cast<ssize_t>(text.size()) ||
        rename(temporary.c_str(), target.c_str()))
        unlink(temporary.c_str());
}
#endif

struct Key {
    uint8_t ascii = 0;
    uint16_t code = 0;
};

Key translate(fcitx::KeySym sym) {
    // The keyboard ABI uses macOS virtual key values for navigation.
    switch (sym) {
    case FcitxKey_Return:
    case FcitxKey_KP_Enter:
        return {0, 0x24};
    case FcitxKey_Tab:
    case FcitxKey_ISO_Left_Tab:
        return {0, 0x30};
    case FcitxKey_space:
        return {' ', 0x31};
    case FcitxKey_BackSpace:
        return {0, 0x33};
    case FcitxKey_Escape:
        return {0, 0x35};
    case FcitxKey_Home:
    case FcitxKey_KP_Home:
        return {0, 0x73};
    case FcitxKey_Page_Up:
    case FcitxKey_KP_Page_Up:
        return {0, 0x74};
    case FcitxKey_End:
    case FcitxKey_KP_End:
        return {0, 0x77};
    case FcitxKey_Page_Down:
    case FcitxKey_KP_Page_Down:
        return {0, 0x79};
    case FcitxKey_Left:
    case FcitxKey_KP_Left:
        return {0, 0x7b};
    case FcitxKey_Right:
    case FcitxKey_KP_Right:
        return {0, 0x7c};
    case FcitxKey_Down:
    case FcitxKey_KP_Down:
        return {0, 0x7d};
    case FcitxKey_Up:
    case FcitxKey_KP_Up:
        return {0, 0x7e};
    default:
        const auto unicode = fcitx::Key::keySymToUnicode(sym);
        return {static_cast<uint8_t>(
                    unicode >= 0x20 && unicode <= 0x7e ? unicode : 0),
                0};
    }
}

bool secure(const fcitx::InputContext &ic) {
    return ic.capabilityFlags().testAny(
        fcitx::CapabilityFlag::PasswordOrSensitive);
}

struct Session final : fcitx::InputContextProperty {
    explicit Session(ChimeEngineHandle *engine) : engine(engine) {}
    ~Session() override { clear(); }

    void clear() {
        if (id) {
            chime_session_destroy(engine, id);
            id = 0;
        }
        ++revision;
    }

    // Fcitx counts Unicode characters. Exclude the selection that typing
    // replaces.
    void sync(const fcitx::InputContext &ic) {
        if (awaitFreshContext || !id || !ic.hasFocus() || secure(ic) ||
            !ic.capabilityFlags().test(fcitx::CapabilityFlag::SurroundingText))
            return;
        const auto &surrounding = ic.surroundingText();
        if (!surrounding.isValid())
            return;
        const auto &text = surrounding.text();
        const auto begin = std::min(surrounding.cursor(), surrounding.anchor());
        const auto end = std::max(surrounding.cursor(), surrounding.anchor());
        const auto start = begin - std::min(begin, 128u);
        const auto first = fcitx::utf8::ncharByteLength(text.begin(), start);
        const auto last = fcitx::utf8::ncharByteLength(text.begin(), begin);
        const auto right = fcitx::utf8::ncharByteLength(text.begin(), end);
        auto stop = right;
        for (int i = 0; i < 32 && stop < static_cast<ssize_t>(text.size());
             ++i) {
            stop += fcitx::utf8::ncharByteLength(text.begin() + stop, 1);
        }
        chime_sync_context_ex(engine, id,
                              text.substr(first, last - first).c_str(),
                              text.substr(right, stop - right).c_str());
    }

    ChimeEngineHandle *engine;
    uint64_t id = 0;
    uint64_t revision = 0;
    uint64_t beforeRefresh = 0;
    bool awaitFreshContext = false;
};

class Candidate final : public fcitx::CandidateWord {
  public:
    Candidate(fcitx::Text text,
              std::function<void(fcitx::InputContext *)> select)
        : CandidateWord(std::move(text)), select_(std::move(select)) {}

    void select(fcitx::InputContext *ic) const override {
        // Applying the result can replace the list that owns this candidate.
        const auto select = select_;
        select(ic);
    }

  private:
    std::function<void(fcitx::InputContext *)> select_;
};

class Chime final : public fcitx::InputMethodEngine {
  public:
    explicit Chime(fcitx::Instance &instance)
        : engine_(
              chime_engine_new_with_dirs(
                  userDirectory().c_str(),
                  installedPath("CHIME_RESOURCE_DIR", "share/chime").c_str()),
              chime_engine_free),
          factory_([this](fcitx::InputContext &) {
              return new Session(engine_.get());
          }),
          contextWatcher_(instance.watchEvent<
                          fcitx::EventType::InputContextSurroundingTextUpdated>(
              fcitx::EventWatcherPhase::PreInputMethod,
              [this](auto &event) {
                  auto &ic = *event.inputContext();
                  auto *session = ic.propertyFor(&factory_);
                  session->awaitFreshContext = secure(ic) || !ic.hasFocus();
                  session->sync(ic);
              })),
          capabilityWatcher_(
              instance
                  .watchEvent<fcitx::EventType::InputContextCapabilityChanged>(
                      fcitx::EventWatcherPhase::PreInputMethod,
                      [this](auto &event) {
                          auto &ic = *event.inputContext();
                          if (secure(ic)) {
                              auto *session = ic.propertyFor(&factory_);
                              session->awaitFreshContext = true;
                              if (session->id)
                                  clear(ic);
                          }
                      }))
#ifdef CHIME_CPU
          ,
          instance_(instance),
          worker_(
              instance.eventLoop(),
              installedPath("CHIME_CPU_WORKER", "lib/chime/chime-cpu").c_str(),
              [this, &instance](uint64_t id, const char *result) {
                  applyReply(instance, id, result);
              },
              [this] {
                  // No matching reply can arrive after the pipe closes.
                  if (commitTimer_)
                      finishCommit();
                  pending_ = {};
                  workerContext_.unwatch();
              }),
          keyWatcher_(
              instance.watchEvent<fcitx::EventType::InputContextKeyEvent>(
                  fcitx::EventWatcherPhase::PreInputMethod,
                  [this](auto &event) {
                      // Finish before the first English key.
                      if (commitTimer_ && pending_.switching &&
                          !event.isRelease() &&
                          pending_.context.get() == event.inputContext())
                          finishCommit();
                  })),
          focusWatcher_(
              instance.watchEvent<fcitx::EventType::InputContextFocusOut>(
                  fcitx::EventWatcherPhase::PreInputMethod,
                  [this](auto &event) { cancel(*event.inputContext()); })),
          destroyWatcher_(
              instance.watchEvent<fcitx::EventType::InputContextDestroyed>(
                  fcitx::EventWatcherPhase::PreInputMethod,
                  [this](auto &event) { cancel(*event.inputContext()); }))
#endif
    {
        instance.inputContextManager().registerProperty("chime-session",
                                                        &factory_);
    }

    void deactivate(const fcitx::InputMethodEntry &,
                    fcitx::InputContextEvent &event) override {
        auto &ic = *event.inputContext();
        // Fcitx consumes a Shift tap before the engine sees it. Only finish
        // composition for that explicit switch, never for focus loss or reset.
        if (event.type() == fcitx::EventType::InputContextSwitchInputMethod &&
            static_cast<fcitx::InputContextSwitchInputMethodEvent &>(event)
                    .reason() == fcitx::InputMethodSwitchedReason::AltTrigger &&
            ic.hasFocus() && !secure(ic)) {
            auto *session = ic.propertyFor(&factory_);
            const auto &panel = ic.inputPanel();
            const auto composing = [&] {
                return session->id && (!panel.preedit().empty() ||
                                       !panel.clientPreedit().empty());
            };
            const auto *mode = std::getenv("CHIME_SHIFT_COMMIT");
            bool raw = mode && std::string_view(mode) == "raw";
#ifdef CHIME_CPU
            // An earlier Space still takes precedence over a raw-mode toggle.
            if ((commitTimer_ && pending_.context.get() == &ic) ||
                (!raw && composing() && panel.candidateList() &&
                 beginCommit(ic, *session, {' ', 0x31}, false))) {
                pending_.switching = true;
                ic.inputPanel().reset();
                update(ic);
                return;
            }
            cancel(ic);
#endif
            if (composing() && !raw && panel.candidateList()) {
                // Use Core's current selection and learning path synchronously.
                apply(ic, *session,
                      chime_process_key(engine_.get(), session->id, ' ', 0x31,
                                        false, false, false));
            }
            // Return preserves any selected prefix and the unconverted suffix.
            if (composing() && ic.hasFocus() && !secure(ic)) {
                apply(ic, *session,
                      chime_process_key(engine_.get(), session->id, 0, 0x24,
                                        false, false, false));
            }
        }
        clear(ic);
    }

    void reset(const fcitx::InputMethodEntry &,
               fcitx::InputContextEvent &event) override {
        clear(*event.inputContext());
    }

    void keyEvent(const fcitx::InputMethodEntry &,
                  fcitx::KeyEvent &event) override {
        auto &ic = *event.inputContext();
        if (!engine_ || event.isRelease() || secure(ic)) {
            return;
        }

#ifdef CHIME_CPU
        // Preserve order even for shortcuts and keys passed through to the app.
        if (commitTimer_ && pending_.context.get() == &ic)
            finishCommit();
#endif
        const auto key = event.key();
        const auto states = key.states();
        using State = fcitx::KeyState;
        auto *session = ic.propertyFor(&factory_);
        if (states.testAny(fcitx::KeyStates(State::Ctrl) | State::Alt |
                           State::Super | State::Super2 | State::Hyper |
                           State::Hyper2 | State::Meta)) {
            if (session->id) {
                clear(ic);
            }
            return;
        }

        const auto translated = translate(key.sym());
        if (!translated.ascii && !translated.code) {
            return;
        }
        // An idle Tab belongs to the application unless we showed a completion.
        const auto &panel = ic.inputPanel();
        if (translated.code == 0x30 && panel.preedit().empty() &&
            panel.clientPreedit().empty() && !panel.candidateList() &&
            panel.auxUp().empty())
            return;
        if (!session->id) {
            session->id =
                chime_session_create(engine_.get(), ic.program().c_str());
            session->sync(ic);
        }
#ifdef CHIME_CPU
        if (!(translated.ascii == ' ' && states.test(State::Shift)) &&
            chime_cpu_implicit_key(engine_.get(), translated.ascii) &&
            beginCommit(ic, *session, translated, states.test(State::Shift))) {
            event.filterAndAccept();
            return;
        }
#endif
        if (session->id &&
            applyKey(ic, *session,
                     chime_process_key(engine_.get(), session->id,
                                       translated.ascii, translated.code,
                                       states.test(State::Shift), false,
                                       false))) {
            event.filterAndAccept();
        }
    }

  private:
#ifdef CHIME_CPU
    struct Pending {
        fcitx::TrackableObjectReference<fcitx::InputContext> context;
        uint64_t session = 0;
        uint64_t revision = 0;
        std::string recovery;
        Key key{};
        bool shift = false;
        bool switching = false;
    };

    static unsigned commitWaitMs() {
        constexpr unsigned defaultWait = 500;
        const char *value = std::getenv("CHIME_COMMIT_WAIT_MS");
        if (!value)
            return defaultWait;
        const auto end = value + std::string_view(value).size();
        unsigned ms = 0;
        const auto parsed = std::from_chars(value, end, ms);
        return parsed.ec == std::errc{} && parsed.ptr == end &&
                       ms <= defaultWait
                   ? ms
                   : defaultWait;
    }

    bool beginCommit(fcitx::InputContext &ic, Session &session, Key key,
                     bool shift) {
        if (!waitMs_ || !worker_.available() || pending_.context.get() != &ic ||
            !session.id || session.id != pending_.session ||
            session.revision != pending_.revision || !ic.hasFocus())
            return false;
        pending_.key = key;
        pending_.shift = shift;
        const auto &panel = ic.inputPanel();
        commitTimer_ = instance_.eventLoop().addTimeEvent(
            CLOCK_MONOTONIC, fcitx::now(CLOCK_MONOTONIC) + waitMs_ * 1000, 1,
            [this](auto *, uint64_t) {
                finishCommit();
                return false;
            });
        if (commitTimer_) {
            const auto *opt = std::getenv("CHIME_RECOVER_SPACE");
            if (key.ascii == ' ' && opt && std::string_view(opt) == "1") {
                const auto list = panel.candidateList();
                if (list && list->size() > 0)
                    pending_.recovery = list->candidate(0).text().toString();
            }
            worker_.expedite(workerRevision_);
        }
        return bool(commitTimer_);
    }

    void finishCommit(const char *result = nullptr) {
        commitTimer_.reset();
        const auto pending = std::exchange(pending_, {});
        auto *ic = pending.context.get();
        if (!ic || !ic->hasFocus() || secure(*ic) ||
            (!pending.switching && instance_.inputMethod(ic) != "chime"))
            return;
        auto *session = ic->propertyFor(&factory_);
        if (session->id != pending.session ||
            session->revision != pending.revision)
            return;
        // Merge into Core without flashing the new list before the commit.
        if (result) {
            if (auto *snapshot =
                    chime_cpu_apply(engine_.get(), session->id, result))
                chime_string_free(snapshot);
        }
        auto *response =
            chime_process_key(engine_.get(), session->id, pending.key.ascii,
                              pending.key.code, pending.shift, false, false);
        if (!pending.switching) {
            applyKey(*ic, *session, response);
            return;
        }
        // The new input method owns the panel now. Only deliver text.
        if (apply(*ic, *session, response, true) && ic->hasFocus() &&
            !secure(*ic))
            apply(*ic, *session,
                  chime_process_key(engine_.get(), session->id, 0, 0x24, false,
                                    false, false),
                  true);
        session->clear();
    }

    void applyReply(fcitx::Instance &instance, uint64_t id,
                    const char *result) {
        auto *ic = pending_.context.get();
        if (id != workerRevision_ || !ic)
            return;
        if (commitTimer_) {
            finishCommit(result);
            return;
        }
        const auto pending = std::exchange(pending_, {});
        auto *session = ic->propertyFor(&factory_);
        if (!ic->hasFocus() || secure(*ic) ||
            instance.inputMethod(ic) != "chime" ||
            session->id != pending.session ||
            session->revision != pending.revision)
            return;
        if (auto *snapshot =
                chime_cpu_apply(engine_.get(), session->id, result)) {
            session->beforeRefresh = session->revision;
            apply(*ic, *session, snapshot);
        }
    }

    void cancel(fcitx::InputContext &ic) {
        if (workerContext_.get() != &ic)
            return;
        if (commitTimer_ && pending_.context.get() == &ic && !ic.hasFocus() &&
            !secure(ic))
            saveRecovery(pending_.recovery);
        if (pending_.switching && pending_.context.get() == &ic)
            ic.propertyFor(&factory_)->clear();
        commitTimer_.reset();
        pending_ = {};
        workerContext_.unwatch();
        worker_.submit(++workerRevision_, nullptr);
    }

    void schedule(fcitx::InputContext &ic, const Session &session) {
        commitTimer_.reset();
        if (!ic.hasFocus() || secure(ic) || !worker_.ensureConnected())
            return;
        const std::unique_ptr<char, decltype(&chime_string_free)> request(
            chime_cpu_request(engine_.get(), session.id), chime_string_free);
        if (!request) {
            const auto &panel = ic.inputPanel();
            if (panel.preedit().empty() && panel.clientPreedit().empty())
                cancel(ic);
            else if (pending_.context.get() == &ic)
                pending_ = {};
            return;
        }

        workerContext_ = ic.watch();
        pending_ = {workerContext_, session.id, session.revision, {}};
        worker_.submit(++workerRevision_, request.get());
    }
#endif

    void clear(fcitx::InputContext &ic) {
#ifdef CHIME_CPU
        cancel(ic);
#endif
        ic.propertyFor(&factory_)->clear();
        ic.inputPanel().reset();
        update(ic);
    }

    static void update(fcitx::InputContext &ic) {
        ic.updatePreedit();
        ic.updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
    }

    bool applyKey(fcitx::InputContext &ic, Session &session, char *raw) {
        const bool handled = apply(ic, session, raw);
#ifdef CHIME_CPU
        if (handled)
            schedule(ic, session);
#endif
        return handled;
    }

    bool apply(fcitx::InputContext &ic, Session &session, char *raw,
               bool detached = false) {
        const std::unique_ptr<char, decltype(&chime_string_free)> response(
            raw, chime_string_free);
        const std::unique_ptr<json_object, decltype(&json_object_put)> result(
            raw ? json_tokener_parse(raw) : nullptr, json_object_put);
        if (!result) {
            return false;
        }
        const auto field = [&result](const char *name) {
            return json_object_object_get(result.get(), name);
        };
        const auto revision = ++session.revision;
        const auto sessionId = session.id;
        auto &panel = ic.inputPanel();
        if (!detached)
            panel.reset();

        const char *committed = json_object_get_string(field("committed_text"));
        const auto replace = json_object_get_int(field("replace_prev_chars"));
        if (replace > 0 &&
            ic.capabilityFlags().test(fcitx::CapabilityFlag::SurroundingText)) {
            ic.deleteSurroundingText(-replace, static_cast<unsigned>(replace));
        }
        if (committed && *committed) {
            ic.commitString(committed);
        }
        if (detached)
            return json_object_get_string_len(field("preedit_text")) > 0;
        if (const char *text = json_object_get_string(field("preedit_text"))) {
            fcitx::Text preedit(text);
            preedit.setCursor(static_cast<int>(std::string_view(text).size()));
            if (ic.capabilityFlags().test(fcitx::CapabilityFlag::Preedit)) {
                panel.setClientPreedit(preedit);
            } else {
                panel.setPreedit(preedit);
            }
        }

        if (const auto *ghost = json_object_get_string(field("ghost_text"));
            ghost && *ghost && panel.preedit().empty() &&
            panel.clientPreedit().empty()) {
            panel.setAuxUp(fcitx::Text(std::string("Tab  ") + ghost));
        }

        auto *candidates = field("candidates");
        if (json_object_is_type(candidates, json_type_array) &&
            json_object_array_length(candidates)) {
            auto list = std::make_unique<fcitx::CommonCandidateList>();
            list->setPageSize(
                static_cast<int>(json_object_array_length(candidates)));
            const auto highlighted =
                json_object_get_int(field("highlighted_index"));
            const auto expanded =
                json_object_get_boolean(field("grid_expanded"));
            if (expanded) {
                // Chime's grid digit shortcuts select within the highlighted
                // row.
                std::vector<std::string> labels(
                    json_object_array_length(candidates));
                const auto row = static_cast<size_t>(highlighted / 5) * 5;
                for (size_t i = row; i < row + 5 && i < labels.size(); ++i) {
                    labels[i] = std::to_string(i - row + 1);
                }
                list->setLabels(labels);
            } else {
                list->setLabels({"1", "2", "3", "4", "5", "6", "7", "8", "9"});
            }
            const char *layout =
                json_object_get_string(field("candidate_layout"));
            list->setLayoutHint(
                expanded || (layout && std::string_view(layout) == "vertical")
                    ? fcitx::CandidateLayoutHint::Vertical
                    : fcitx::CandidateLayoutHint::Horizontal);
            for (size_t i = 0; i < json_object_array_length(candidates); ++i) {
                auto *candidate = json_object_array_get_idx(candidates, i);
                const char *text = json_object_get_string(
                    json_object_object_get(candidate, "text"));
                list->append<Candidate>(
                    fcitx::Text(text),
                    [this, i, revision, sessionId](auto *target) {
                        auto *state = target->propertyFor(&factory_);
                        if (!target->hasFocus() || secure(*target) ||
                            state->id != sessionId)
                            return;
#ifdef CHIME_CPU
                        if (commitTimer_)
                            return;
                        if (state->beforeRefresh == revision &&
                            state->revision == revision + 1) {
                            applyKey(*target, *state,
                                     chime_cpu_select_previous(engine_.get(),
                                                               state->id, i));
                            return;
                        }
#endif
                        if (state->revision == revision) {
                            applyKey(*target, *state,
                                     chime_select_candidate(engine_.get(),
                                                            state->id, i));
                        }
                    });
            }
            list->setGlobalCursorIndex(highlighted);
            panel.setCandidateList(std::move(list));
        }
        update(ic);
        return json_object_get_boolean(field("handled"));
    }

    std::unique_ptr<ChimeEngineHandle, decltype(&chime_engine_free)> engine_;
    fcitx::FactoryFor<Session> factory_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>>
        contextWatcher_, capabilityWatcher_;
#ifdef CHIME_CPU
    Pending pending_;
    fcitx::TrackableObjectReference<fcitx::InputContext> workerContext_;
    uint64_t workerRevision_ = 0;
    fcitx::Instance &instance_;
    const unsigned waitMs_ = commitWaitMs();
    std::unique_ptr<fcitx::EventSourceTime> commitTimer_;
    chime::CpuWorker worker_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> keyWatcher_,
        focusWatcher_, destroyWatcher_;
#endif
};

class ChimeFactory final : public fcitx::AddonFactory {
  public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override {
        return new Chime(*manager->instance());
    }
};
} // namespace

FCITX_ADDON_FACTORY(ChimeFactory)
