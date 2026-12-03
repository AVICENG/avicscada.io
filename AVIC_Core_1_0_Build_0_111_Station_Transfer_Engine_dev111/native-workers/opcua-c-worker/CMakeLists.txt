cmake_minimum_required(VERSION 3.20)
project(avic_opcua_c_worker VERSION 0.1.0 LANGUAGES C)
include(FetchContent)
include(CTest)
find_package(Python3 COMPONENTS Interpreter QUIET)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)
set(CMAKE_POLICY_VERSION_MINIMUM 3.5)

set(JANSSON_BUILD_SHARED_LIBS OFF CACHE BOOL "" FORCE)
set(JANSSON_EXAMPLES OFF CACHE BOOL "" FORCE)
set(JANSSON_WITHOUT_TESTS ON CACHE BOOL "" FORCE)
FetchContent_Declare(jansson
  GIT_REPOSITORY https://github.com/akheron/jansson.git
  GIT_TAG v2.14.1
  GIT_SHALLOW TRUE)
FetchContent_MakeAvailable(jansson)

if(NOT WIN32)
  find_package(Threads REQUIRED)
  find_library(UUID_LIBRARY NAMES uuid REQUIRED)
endif()

add_executable(avic-opcua-c-worker src/main.c)
target_link_libraries(avic-opcua-c-worker PRIVATE jansson)
target_include_directories(avic-opcua-c-worker PRIVATE
  "${jansson_BINARY_DIR}/include"
  "${jansson_SOURCE_DIR}/src")
if(WIN32)
  target_link_libraries(avic-opcua-c-worker PRIVATE Rpcrt4)
else()
  target_link_libraries(avic-opcua-c-worker PRIVATE Threads::Threads ${UUID_LIBRARY})
endif()
if(MSVC)
  target_compile_options(avic-opcua-c-worker PRIVATE /W4 /WX)
else()
  target_compile_options(avic-opcua-c-worker PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()
if(BUILD_TESTING AND Python3_Interpreter_FOUND)
  add_test(NAME opcua_worker_ipc_lifecycle
    COMMAND ${Python3_EXECUTABLE}
            ${CMAKE_CURRENT_SOURCE_DIR}/tests/test_ipc_lifecycle.py
            $<TARGET_FILE:avic-opcua-c-worker>)
endif()

install(TARGETS avic-opcua-c-worker RUNTIME DESTINATION bin)
