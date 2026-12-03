cmake_minimum_required(VERSION 3.20)
project(avic_mqtt_paho_c_worker VERSION 0.1.0 LANGUAGES C)

include(FetchContent)
include(CTest)

# Jansson 2.14.1 uses the legacy cmake_minimum_required(VERSION 2.8).
# CMake 4.x removed that compatibility level; keep the dependency buildable
# without modifying upstream source.
set(CMAKE_POLICY_VERSION_MINIMUM 3.5)
set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)

set(PAHO_BUILD_SHARED OFF CACHE BOOL "" FORCE)
set(PAHO_BUILD_STATIC ON CACHE BOOL "" FORCE)
set(PAHO_BUILD_SAMPLES OFF CACHE BOOL "" FORCE)
set(PAHO_BUILD_DOCUMENTATION OFF CACHE BOOL "" FORCE)
set(PAHO_ENABLE_TESTING OFF CACHE BOOL "" FORCE)
set(PAHO_ENABLE_CPACK OFF CACHE BOOL "" FORCE)
set(PAHO_WITH_SSL ON CACHE BOOL "" FORCE)
find_package(OpenSSL REQUIRED)
FetchContent_Declare(paho_mqtt_c
  GIT_REPOSITORY https://github.com/eclipse-paho/paho.mqtt.c.git
  GIT_TAG v1.3.16 GIT_SHALLOW TRUE)
FetchContent_MakeAvailable(paho_mqtt_c)

set(JANSSON_BUILD_SHARED_LIBS OFF CACHE BOOL "" FORCE)
set(JANSSON_EXAMPLES OFF CACHE BOOL "" FORCE)
set(JANSSON_WITHOUT_TESTS ON CACHE BOOL "" FORCE)
FetchContent_Declare(jansson
  GIT_REPOSITORY https://github.com/akheron/jansson.git
  GIT_TAG v2.14.1 GIT_SHALLOW TRUE)
FetchContent_MakeAvailable(jansson)

if(NOT WIN32)
  find_package(Threads REQUIRED)
  find_library(UUID_LIBRARY NAMES uuid REQUIRED)
endif()

add_executable(avic-mqtt-paho-c-worker src/main.c src/mqtt_config.c src/mqtt_payload.c)
target_link_libraries(avic-mqtt-paho-c-worker PRIVATE paho-mqtt3a-static jansson OpenSSL::SSL OpenSSL::Crypto)
target_include_directories(avic-mqtt-paho-c-worker PRIVATE
  "${jansson_BINARY_DIR}/include"
  "${jansson_SOURCE_DIR}/src")
if(WIN32)
  target_link_libraries(avic-mqtt-paho-c-worker PRIVATE Rpcrt4)
else()
  target_link_libraries(avic-mqtt-paho-c-worker PRIVATE Threads::Threads ${UUID_LIBRARY})
endif()
if(MSVC)
  target_compile_options(avic-mqtt-paho-c-worker PRIVATE /W4 /WX)
else()
  target_compile_options(avic-mqtt-paho-c-worker PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()
install(TARGETS avic-mqtt-paho-c-worker RUNTIME DESTINATION bin)

if(BUILD_TESTING)
  add_executable(avic-mqtt-config-tests tests/mqtt_config_tests.c src/mqtt_config.c)
  target_include_directories(avic-mqtt-config-tests PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/src"
    "${jansson_BINARY_DIR}/include"
    "${jansson_SOURCE_DIR}/src")
  target_link_libraries(avic-mqtt-config-tests PRIVATE jansson)
  if(MSVC)
    target_compile_options(avic-mqtt-config-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-mqtt-config-tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME avic_mqtt_config_tests COMMAND avic-mqtt-config-tests)

  add_executable(avic-mqtt-payload-tests tests/mqtt_payload_tests.c src/mqtt_payload.c)
  target_include_directories(avic-mqtt-payload-tests PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/src"
    "${jansson_BINARY_DIR}/include"
    "${jansson_SOURCE_DIR}/src")
  target_link_libraries(avic-mqtt-payload-tests PRIVATE jansson)
  if(MSVC)
    target_compile_options(avic-mqtt-payload-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-mqtt-payload-tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME avic_mqtt_payload_tests COMMAND avic-mqtt-payload-tests)

  find_package(Python3 REQUIRED COMPONENTS Interpreter)
  add_test(
    NAME avic_mqtt_c_worker_ipc_smoke
    COMMAND ${Python3_EXECUTABLE}
      ${CMAKE_CURRENT_SOURCE_DIR}/../../tools/mqtt_c_worker_smoke.py
      $<TARGET_FILE:avic-mqtt-paho-c-worker>)
endif()
