cmake_minimum_required(VERSION 3.21)

project(VoxType VERSION 1.0.0 LANGUAGES CXX RC)

# The frontend draws; it decides nothing. Everything it shows arrives from the Rust backend over the
# control channel, which is why this target links Qt::Core, Qt::Gui and Qt::Widgets and nothing else.
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_AUTOMOC ON)
set(CMAKE_AUTORCC ON)
set(CMAKE_INCLUDE_CURRENT_DIR ON)

if(NOT CMAKE_BUILD_TYPE)
    set(CMAKE_BUILD_TYPE Release CACHE STRING "" FORCE)
endif()

# Qt lives inside the project tree so the build needs nothing installed system-wide.
if(NOT DEFINED QT_DIR)
    get_filename_component(_repo "${CMAKE_CURRENT_SOURCE_DIR}/.." ABSOLUTE)
    set(QT_DIR "${_repo}/.deps/qt/6.8.3/msvc2022_64" CACHE PATH "Qt 6 installation prefix")
endif()
if(NOT EXISTS "${QT_DIR}/lib/cmake/Qt6")
    message(FATAL_ERROR "Qt 6 not found at ${QT_DIR}; pass -DQT_DIR=<prefix>")
endif()
list(APPEND CMAKE_PREFIX_PATH "${QT_DIR}")

find_package(Qt6 6.5 REQUIRED COMPONENTS Core Gui Widgets Network)

qt_add_executable(VoxType WIN32
    src/main.cpp
    src/backend.cpp
    src/backend.h
    src/theme.cpp
    src/theme.h
    src/icons.cpp
    src/icons.h
    src/text.cpp
    src/text.h
    src/waveform.cpp
    src/waveform.h
    src/indicator.cpp
    src/indicator.h
    src/ui.h
    src/uipages.cpp
    src/uipages.h
    src/mainwindow.cpp
    src/mainwindow.h
    resources/app.rc
)

target_compile_options(VoxType PRIVATE /W4 /utf-8 /permissive- /Zc:__cplusplus)
target_compile_definitions(VoxType PRIVATE
    UNICODE
    _UNICODE
    NOMINMAX
    WIN32_LEAN_AND_MEAN
    _CRT_SECURE_NO_WARNINGS
)

# psapi only for GetProcessMemoryInfo, which is how the Performance page reports the interface's own use.
target_link_libraries(VoxType PRIVATE Qt6::Core Qt6::Gui Qt6::Widgets Qt6::Network psapi)

# The DPI awareness declaration has to travel with the executable: it decides whether the coordinates the
# interface is laid out in are the pixels it is drawn at. Handing the linker our manifest replaces the
# generic one it would otherwise embed, instead of adding a second copy of it.
get_filename_component(_manifest "${CMAKE_CURRENT_SOURCE_DIR}/resources/app.manifest" ABSOLUTE)
target_link_options(VoxType PRIVATE "/MANIFEST:EMBED" "/MANIFESTINPUT:${_manifest}")

set_target_properties(VoxType PROPERTIES
    OUTPUT_NAME "VoxType"
    WIN32_EXECUTABLE TRUE
)

install(TARGETS VoxType RUNTIME DESTINATION .)