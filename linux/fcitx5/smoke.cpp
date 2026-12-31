#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <functional>
#include <iostream>
#include <stdexcept>
#include <string_view>

#include <fcitx-utils/event.h>
#include <fcitx/addonmanager.h>
#include <fcitx/focusgroup.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/surroundingtext.h>

namespace {

void require(bool condition, const char *message) {
    if (!condition) {
        throw std::runtime_error(message);
    }
}

class Context final : public fcitx::InputContext {
  public:
    Context(fcitx::Instance &instance, fcitx::FocusGroup &group,
            const char *app)
        : InputContext(instance.inputContextManager(), app) {
        setFocusGroup(&group);
        setCapabilityFlags(fcitx::CapabilityFlag::Preedit);
        created();
    }
    ~Context() override { destroy(); }

    const char *frontend() const override { return "chime-test"; }

    bool send(fcitx::KeySym sym,
              fcitx::KeyStates states = fcitx::KeyState::NoState) {
        fcitx::KeyEvent event(this, fcitx::Key(sym, states));
        return keyEvent(event);
    }

    void type(std::string_view input) {
        for (const auto ch : input) {
            require(send(static_cast<fcitx::KeySym>(ch)),
                    "composition key passed through");
        }
    }

    std::string firstCandidate() {
        auto list = inputPanel().candidateList();
        require(list && list->size() > 0, "no candidates visible");
        return list->candidate(0).text().toString();
    }

    bool hasCandidate(std::string_view expected) {
        auto list = inputPanel().candidateList();
        for (int i = 0; list && i < list->size(); ++i) {
            if (list->candidate(i).text().toString() == expected)
                return true;
        }
        return false;
    }

    std::string committed;
    std::string preedit;
    std::function<void()> onPreedit;

  protected:
    void updatePreeditImpl() override {
        preedit = inputPanel().clientPreedit().toString();
        if (onPreedit)
            onPreedit();
    }
    void commitStringImpl(const std::string &text) override {
        committed += text;
    }
    void deleteSurroundingTextImpl(int, unsigned int) override {}
    void forwardKeyImpl(const fcitx::ForwardKeyEvent &) override {}
};

void testCpu(fcitx::Instance &instance, const char *keys) {
    fcitx::FocusGroup group("chime-test", instance.inputContextManager());
    Context editor(instance, group, "test-editor");
    Context other(instance, group, "test-other");
    editor.focusIn();
    instance.setCurrentInputMethod("chime");

    editor.type("nihao");
    require(editor.send(FcitxKey_Escape), "could not cancel pending request");
    require(editor.preedit.empty(), "escape left active preedit");

    editor.type("nihao");
    editor.setCapabilityFlags(
        fcitx::CapabilityFlags(fcitx::CapabilityFlag::Preedit) |
        fcitx::CapabilityFlag::Sensitive);
    require(editor.preedit.empty(), "sensitive field retained preedit");
    require(!editor.send(FcitxKey_a), "sensitive key was intercepted");
    editor.setCapabilityFlags(fcitx::CapabilityFlag::Preedit);

    editor.type("nihao");
    other.focusIn();
    require(editor.preedit.empty(), "focus loss left active preedit");
    other.surroundingText().setText("写代码时，", 5, 5);
    other.setCapabilityFlags(
        fcitx::CapabilityFlags(fcitx::CapabilityFlag::Preedit) |
        fcitx::CapabilityFlag::SurroundingText);
    other.updateSurroundingText();
    other.type(keys);
    require(!other.preedit.empty(), "Stage 1 preedit must be immediate");
    const auto stageOneCandidates = other.inputPanel().candidateList();
    const char *expected = std::getenv("CHIME_TEST_CPU_CANDIDATE");
    if (std::string_view(keys) == "nihao")
        require(!other.hasCandidate(expected),
                "test candidate already in Stage 1");

    auto &loop = instance.eventLoop();
    const auto editorCommitted = editor.committed;
    const auto otherCommitted = other.committed;
    bool refreshed = false;
    bool stale = false;
    bool committed = false;
    other.onPreedit = [&] {
        stale |= other.hasCandidate("过期");
        if (other.inputPanel().candidateList() != stageOneCandidates &&
            other.hasCandidate(expected)) {
            refreshed = true;
            committed = editor.committed != editorCommitted ||
                        other.committed != otherCommitted;
            loop.exit();
        }
    };
    editor.onPreedit = [&] { stale |= !editor.preedit.empty(); };
    auto timeout = loop.addTimeEvent(CLOCK_MONOTONIC,
                                     fcitx::now(CLOCK_MONOTONIC) + 30000000, 0,
                                     [&loop](auto *, uint64_t) {
                                         loop.exit();
                                         return false;
                                     });
    loop.exec();
    editor.onPreedit = {};
    other.onPreedit = {};

    require(!stale, "superseded result refreshed the input panel");
    require(refreshed, "CPU candidate did not reach Fcitx");
    require(!committed, "async result committed text");
    const auto firstCandidate = other.firstCandidate();
    require(other.send(FcitxKey_space), "space did not select the candidate");
    require(other.committed == otherCommitted + firstCandidate &&
                other.preedit.empty(),
            "space did not commit the displayed first candidate");
}

void testCpuWait(fcitx::Instance &instance, std::string_view mode) {
    fcitx::FocusGroup group("chime-test", instance.inputContextManager());
    Context editor(instance, group, "test-editor");
    editor.focusIn();
    instance.setCurrentInputMethod("chime");
    editor.type("wowanshangyoudianshi");
    const auto initial = editor.firstCandidate();
    const std::string_view refined = "我晚上有点事";
    require(initial != refined,
            "fixture does not distinguish the first candidate");
    const auto started = fcitx::now(CLOCK_MONOTONIC);
    if (mode == "digit" || mode == "click") {
        if (mode == "digit")
            require(editor.send(FcitxKey_1), "digit passed through");
        else {
            auto list = editor.inputPanel().candidateList();
            list->candidate(0).select(&editor);
        }
        require(editor.committed == initial, "explicit selection changed");
        return;
    }
    require(
        editor.send(mode == "punctuation" ? FcitxKey_comma : FcitxKey_space),
        "implicit key passed through");
    require(editor.committed.empty() && !editor.preedit.empty(),
            "space committed before the event loop could dispatch");

    const auto recovery =
        std::filesystem::path(std::getenv("XDG_RUNTIME_DIR")) /
        "chime-recovery.txt";
    if (mode == "blur" || mode == "private-blur") {
        Context target(instance, group, "test-target");
        target.focusIn();
        require(target.committed.empty(), "commit leaked across focus");
        if (mode == "private-blur") {
            require(!std::filesystem::exists(recovery),
                    "recovery enabled by default");
        } else {
            std::ifstream input(recovery);
            std::string text;
            std::getline(input, text);
            require(text == initial, "missing or incorrect recovery candidate");
            require(std::filesystem::status(recovery).permissions() ==
                        (std::filesystem::perms::owner_read |
                         std::filesystem::perms::owner_write),
                    "recovery permissions are not private");
        }
        return;
    }
    if (mode == "next-key") {
        require(editor.send(FcitxKey_n), "next key passed through");
        require(
            editor.committed == initial && editor.preedit == "n",
            "next key did not commit the old composition before starting the "
            "new one");
    } else if (mode == "sensitive") {
        editor.setCapabilityFlags(
            fcitx::CapabilityFlags(fcitx::CapabilityFlag::Preedit) |
            fcitx::CapabilityFlag::Sensitive);
        require(editor.preedit.empty() && !editor.inputPanel().candidateList(),
                "sensitive transition left composition visible");
    }

    auto &loop = instance.eventLoop();
    if (mode == "reconnect") {
        bool recovered = false;
        editor.onPreedit = [&] {
            if (editor.hasCandidate("拟好")) {
                recovered = true;
                loop.exit();
            }
        };
        auto retry = loop.addTimeEvent(CLOCK_MONOTONIC, started + 3500000, 1,
                                       [&](auto *, uint64_t) {
                                           editor.type("nihao");
                                           return false;
                                       });
        auto deadline = loop.addTimeEvent(CLOCK_MONOTONIC, started + 6000000, 1,
                                          [&](auto *, uint64_t) {
                                              loop.exit();
                                              return false;
                                          });
        loop.exec();
        editor.onPreedit = {};
        require(recovered && editor.committed == initial,
                "failed to reconnect or duplicate commit after helper exit");
        return;
    }
    uint64_t committedAt = 0;
    const bool awaiting = mode == "reply" || mode == "punctuation" ||
                          mode == "timeout" || mode == "disconnect";
    if (awaiting) {
        editor.onPreedit = [&] {
            if (!editor.committed.empty()) {
                committedAt = fcitx::now(CLOCK_MONOTONIC);
                loop.exit();
            }
        };
    }
    const auto timeoutUs = awaiting ? 2000000 : 300000;
    auto timeout = loop.addTimeEvent(CLOCK_MONOTONIC, started + timeoutUs, 0,
                                     [&loop](auto *, uint64_t) {
                                         loop.exit();
                                         return false;
                                     });
    loop.exec();
    editor.onPreedit = {};

    require(!std::filesystem::exists(recovery), "unexpected recovery file");
    if (mode == "punctuation") {
        require(editor.committed == std::string(refined) + "，",
                "punctuation lost neural candidate");
    } else if (mode == "reply") {
        require(editor.committed == refined && editor.preedit.empty(),
                "worker reply did not commit the refined first candidate");
    } else if (mode == "disconnect") {
        require(committedAt > started && committedAt < started + 500000 &&
                    editor.committed == initial && editor.preedit.empty(),
                "helper exit did not release the pending Space before timeout");
        editor.type("nihao");
        const auto fallback = editor.firstCandidate();
        require(editor.send(FcitxKey_space) &&
                    editor.committed == initial + fallback,
                "disconnected helper blocked subsequent Stage 1 input");
    } else if (mode == "timeout") {
        require(committedAt >= started + 500000 &&
                    editor.committed == initial && editor.preedit.empty(),
                "timeout did not commit the original first candidate after the "
                "wait");
    } else if (mode == "next-key") {
        require(editor.committed == initial && editor.preedit == "n",
                "old wait timer disturbed the new composition");
    } else {
        require(mode == "sensitive", "unknown wait test mode");
        require(editor.committed.empty() && editor.preedit.empty() &&
                    !editor.inputPanel().candidateList(),
                "reply or timer revived composition in a sensitive field");
    }
}

void testShift(fcitx::Instance &instance, std::string_view mode) {
    fcitx::FocusGroup group("chime-test", instance.inputContextManager());
    Context editor(instance, group, "test-editor");
    editor.focusIn();
    instance.setCurrentInputMethod("chime");
    const bool pending = mode == "shift-space";
    const bool neural = mode == "shift-neural";
    editor.type(pending || neural ? "nihao" : "nihk");
    require(editor.firstCandidate() == "你好", "unexpected initial candidate");
    if (pending) {
        require(editor.send(FcitxKey_space) && editor.committed.empty(),
                "Space did not enter the wait state");
    }
    editor.send(FcitxKey_Shift_L);
    fcitx::KeyEvent release(
        &editor, fcitx::Key(FcitxKey_Shift_L, fcitx::KeyState::Shift), true);
    editor.keyEvent(release);
    require(instance.inputMethod(&editor) == "keyboard-us",
            "Shift did not switch input methods");
    if (neural || pending) {
        require(editor.committed.empty(),
                "Shift committed before worker reply");
        auto &loop = instance.eventLoop();
        auto timeout = loop.addTimeEvent(CLOCK_MONOTONIC,
                                         fcitx::now(CLOCK_MONOTONIC) + 700000,
                                         1, [&loop](auto *, uint64_t) {
                                             loop.exit();
                                             return false;
                                         });
        loop.exec();
        require(editor.committed == "拟好", "Shift lost neural candidate");
    } else
        require(editor.committed == (mode == "shift-raw" ? "nihk" : "你好"),
                "Shift lost or duplicated the composition");
    require(editor.preedit.empty() && !editor.inputPanel().candidateList(),
            "Shift left stale preedit");
}

void test(fcitx::Instance &instance) {
    fcitx::FocusGroup group("chime-test", instance.inputContextManager());
    Context editor(instance, group, "test-editor");
    Context other(instance, group, "test-other");

    editor.focusIn();
    instance.setCurrentInputMethod("chime");
    if (std::getenv("CHIME_TEST_SCHEME")) {
        editor.type("nihc");
        require(editor.firstCandidate() == "你好", "Xiaohe candidate differs");
        return;
    }

    editor.setCapabilityFlags(
        fcitx::CapabilityFlags(fcitx::CapabilityFlag::Preedit) |
        fcitx::CapabilityFlag::SurroundingText);
    editor.surroundingText().setText("🙂数3选择后", 5, 3);
    editor.updateSurroundingText();
    require(editor.send(FcitxKey_period) && editor.committed == ".",
            "decimal point lost Unicode cursor context");
    editor.surroundingText().setText("中文3", 2, 2);
    editor.updateSurroundingText();
    require(editor.send(FcitxKey_period) && editor.committed == ".。",
            "cursor move did not refresh context");
    editor.committed.clear();
    editor.surroundingText().setText("天生我材必有用", 7, 7);
    editor.updateSurroundingText();
    require(!editor.send(FcitxKey_Tab) && editor.committed.empty(),
            "idle Tab accepted an invisible completion");
    editor.setCapabilityFlags(fcitx::CapabilityFlag::Preedit);
    editor.type("shi");
    const auto initial = editor.inputPanel().candidateList();
    require(initial && initial->size() > 0, "paging input has no candidates");
    const int first = initial->cursorIndex();
    require(editor.send(FcitxKey_Page_Down), "page down passed through");
    require(editor.inputPanel().candidateList()->cursorIndex() != first,
            "page down left candidate unchanged");
    require(editor.send(FcitxKey_Page_Up), "page up passed through");
    require(editor.inputPanel().candidateList()->cursorIndex() == first,
            "page up did not restore initial candidate");
    require(editor.send(FcitxKey_Escape), "expanded grid did not collapse");
    require(editor.send(FcitxKey_Escape), "page composition did not cancel");
    editor.type("nihao");
    require(!editor.preedit.empty(), "client did not see preedit");
    require(editor.firstCandidate() == "你好",
            "unexpected full Pinyin candidate");
    require(editor.send(FcitxKey_BackSpace), "backspace passed through");
    require(editor.preedit.find("hao") == std::string::npos,
            "backspace left the preedit unchanged");
    editor.type("o");
    require(editor.send(FcitxKey_1), "candidate number passed through");
    require(editor.committed == "你好" && editor.preedit.empty(),
            "selection did not commit candidate");
    require(editor.send(FcitxKey_comma), "punctuation passed through");
    require(editor.committed == "你好，", "Chinese punctuation did not commit");
    editor.type("nihao");
    auto list = editor.inputPanel().candidateList();
    list->candidate(0).select(&editor);
    require(editor.committed == "你好，你好", "click did not commit candidate");

    editor.type("tianshengwocai");
    require(editor.send(FcitxKey_Tab) &&
                editor.inputPanel().auxUp().toString().find("千金散尽还复来") !=
                    std::string::npos,
            "missing Tab continuation preview");
    require(editor.send(FcitxKey_Tab) &&
                editor.committed.ends_with("，千金散尽还复来"),
            "Tab did not accept visible continuation");
    require(editor.send(FcitxKey_Escape) && editor.inputPanel().auxUp().empty(),
            "Escape did not dismiss continuation");
    editor.type("ni");
    other.focusIn();
    require(other.preedit.empty() && other.committed.empty(),
            "composition leaked to other app");
    editor.focusIn();
    require(editor.preedit.empty() && !editor.inputPanel().candidateList(),
            "composition survived focus loss");
    editor.type("ni");
    require(editor.send(FcitxKey_Escape) && editor.preedit.empty(),
            "escape did not clear composition");

    editor.type("ni");
    editor.setCapabilityFlags(
        fcitx::CapabilityFlags(fcitx::CapabilityFlag::Password) |
        fcitx::CapabilityFlag::Preedit);
    require(editor.preedit.empty() && !editor.inputPanel().candidateList(),
            "password field exposed composition");
    require(!editor.send(FcitxKey_a) && !editor.send(FcitxKey_space),
            "password input was intercepted");
    editor.setCapabilityFlags(
        fcitx::CapabilityFlags(fcitx::CapabilityFlag::Sensitive) |
        fcitx::CapabilityFlag::Preedit);
    require(!editor.send(FcitxKey_a), "sensitive input was intercepted");
    editor.setCapabilityFlags(fcitx::CapabilityFlag::Preedit);
    editor.type("ni");
    require(editor.firstCandidate() == "你",
            "protected keystrokes contaminated composition");
    require(!editor.send(FcitxKey_c, fcitx::KeyState::Ctrl),
            "Ctrl+C was intercepted");
    require(editor.preedit.empty(), "Ctrl+C left an active composition");
}
} // namespace

int main(int argc, char **argv) {
    try {
        fcitx::Instance instance(argc, argv);
        instance.addonManager().registerDefaultLoader(nullptr);
        instance.initialize();
        if (const char *shift = std::getenv("CHIME_TEST_SHIFT")) {
            testShift(instance, shift);
        } else if (const char *mode = std::getenv("CHIME_TEST_CPU_WAIT")) {
            testCpuWait(instance, mode);
        } else if (const char *keys = std::getenv("CHIME_TEST_CPU_KEYS")) {
            testCpu(instance, keys);
        } else {
            test(instance);
        }
    } catch (const std::exception &error) {
        std::cerr << error.what() << '\n';
        return 1;
    }
}
