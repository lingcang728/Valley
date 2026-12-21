cmake_minimum_required(VERSION 3.22.1)
project("valley_nano_jni" LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(
    valley_nano_jni
    SHARED
    valley_nano_jni.cpp
)

if (ANDROID_ABI STREQUAL "arm64-v8a")
    target_compile_options(valley_nano_jni PRIVATE -O3 -ffast-math)
endif ()

find_library(log-lib log)

target_link_libraries(
    valley_nano_jni
    ${log-lib}
)
