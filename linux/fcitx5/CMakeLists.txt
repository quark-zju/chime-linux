cmake_minimum_required(VERSION 3.16)
project(chime_fcitx5 LANGUAGES CXX)

find_package(Fcitx5Core 5.1 REQUIRED)
find_package(PkgConfig REQUIRED)
pkg_check_modules(JsonC REQUIRED IMPORTED_TARGET json-c)

set(CHIME_FFI_LIBRARY "" CACHE FILEPATH "Keyboard-only chime-ffi shared or static library")
if(NOT EXISTS "${CHIME_FFI_LIBRARY}")
    message(FATAL_ERROR "Set CHIME_FFI_LIBRARY to a built keyboard-only chime-ffi library")
endif()

option(CHIME_CPU "Enable the optional CPU worker for neural candidates" OFF)
add_library(chime MODULE chime.cpp)
if(CHIME_CPU)
    target_sources(chime PRIVATE cpu_worker.cpp)
    target_compile_definitions(chime PRIVATE CHIME_CPU)
endif()
target_compile_features(chime PRIVATE cxx_std_20)
target_include_directories(chime PRIVATE ../../crates/ffi/include)
target_link_libraries(chime PRIVATE Fcitx5::Core PkgConfig::JsonC "${CHIME_FFI_LIBRARY}")
target_link_options(chime PRIVATE LINKER:-z,defs)

include(CTest)
if(BUILD_TESTING)
    add_executable(chime-fcitx5-test smoke.cpp)
    target_compile_features(chime-fcitx5-test PRIVATE cxx_std_20)
    target_link_libraries(chime-fcitx5-test PRIVATE Fcitx5::Core)
    add_test(NAME chime-fcitx5-smoke
             COMMAND sh "${CMAKE_CURRENT_SOURCE_DIR}/smoke.sh" "${CMAKE_CURRENT_SOURCE_DIR}"
                     "$<TARGET_FILE:chime>" "$<TARGET_FILE:chime-fcitx5-test>")
    set_tests_properties(chime-fcitx5-smoke PROPERTIES SKIP_RETURN_CODE 77)
    if(CHIME_CPU)
        foreach(mode IN ITEMS shift shift-raw shift-space shift-neural xdg home fixture real socket socket-microsoft wait-reply wait-digit wait-click wait-punctuation wait-timeout wait-next-key wait-sensitive wait-disconnect wait-reconnect wait-blur wait-private-blur)
            add_test(NAME chime-fcitx5-cpu-${mode}
                     COMMAND sh "${CMAKE_CURRENT_SOURCE_DIR}/smoke.sh" "${CMAKE_CURRENT_SOURCE_DIR}"
                             "$<TARGET_FILE:chime>" "$<TARGET_FILE:chime-fcitx5-test>" "${mode}")
            set_tests_properties(chime-fcitx5-cpu-${mode} PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 40)
        endforeach()
    endif()
endif()
