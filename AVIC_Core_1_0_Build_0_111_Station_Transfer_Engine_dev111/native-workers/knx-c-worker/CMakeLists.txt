cmake_minimum_required(VERSION 3.20)
project(avic_knx_c_worker VERSION 0.1.0 LANGUAGES C)
include(CTest)

# KNX uses the same protocol-agnostic v1 frame and OS transport as other C Workers.
add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1
  ${CMAKE_CURRENT_BINARY_DIR}/worker-data-plane-v1)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)

find_package(PkgConfig QUIET)
if(PkgConfig_FOUND)
  pkg_check_modules(JANSSON QUIET IMPORTED_TARGET jansson)
endif()
if(NOT TARGET PkgConfig::JANSSON)
  find_path(JANSSON_INCLUDE_DIR jansson.h REQUIRED)
  find_library(JANSSON_LIBRARY NAMES jansson REQUIRED)
  add_library(jansson_external UNKNOWN IMPORTED)
  set_target_properties(jansson_external PROPERTIES
    IMPORTED_LOCATION "${JANSSON_LIBRARY}"
    INTERFACE_INCLUDE_DIRECTORIES "${JANSSON_INCLUDE_DIR}")
  set(JANSSON_TARGET jansson_external)
else()
  set(JANSSON_TARGET PkgConfig::JANSSON)
endif()

add_library(avic-knx-codec STATIC src/knxnetip_codec.c)
target_include_directories(avic-knx-codec PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/src)
if(NOT WIN32)
  target_link_libraries(avic-knx-codec PUBLIC m)
endif()
if(MSVC)
  target_compile_options(avic-knx-codec PRIVATE /W4 /WX)
else()
  target_compile_options(avic-knx-codec PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()

add_executable(avic-knx-c-worker
  src/main.c src/tunneling_transport.c src/telemetry_batch.c src/telemetry_publisher.c)
target_link_libraries(avic-knx-c-worker PRIVATE
  avic-knx-codec ${JANSSON_TARGET} avic_worker_data_v1 avic_worker_retry)
if(WIN32)
  target_link_libraries(avic-knx-c-worker PRIVATE avic_worker_named_pipe_client)
elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
  target_link_libraries(avic-knx-c-worker PRIVATE avic_worker_uds_client)
else()
  message(FATAL_ERROR "KNX Worker Data Plane v1 supports Linux and Windows only")
endif()
if(WIN32)
  target_link_libraries(avic-knx-c-worker PRIVATE ws2_32 Rpcrt4)
else()
  find_library(UUID_LIBRARY NAMES uuid REQUIRED)
  target_link_libraries(avic-knx-c-worker PRIVATE ${UUID_LIBRARY})
endif()
if(MSVC)
  target_compile_options(avic-knx-c-worker PRIVATE /W4 /WX)
  target_compile_definitions(avic-knx-c-worker PRIVATE _CRT_SECURE_NO_WARNINGS)
else()
  target_compile_options(avic-knx-c-worker PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()

if(BUILD_TESTING)
  add_executable(avic-knx-codec-tests tests/test_knxnetip_codec.c)
  target_link_libraries(avic-knx-codec-tests PRIVATE avic-knx-codec)
  if(MSVC)
    target_compile_options(avic-knx-codec-tests PRIVATE /W4 /WX /UNDEBUG)
  else()
    target_compile_options(avic-knx-codec-tests PRIVATE -Wall -Wextra -Wpedantic -Werror -UNDEBUG)
  endif()
  if(NOT MSVC)
    target_link_libraries(avic-knx-codec-tests PRIVATE m)
  endif()
  add_test(NAME knxnetip-codec COMMAND avic-knx-codec-tests)

  add_executable(avic-knx-telemetry-batch-tests
    tests/test_telemetry_batch.c src/telemetry_batch.c)
  target_link_libraries(avic-knx-telemetry-batch-tests PRIVATE ${JANSSON_TARGET})
  target_include_directories(avic-knx-telemetry-batch-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  if(MSVC)
    target_compile_options(avic-knx-telemetry-batch-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-knx-telemetry-batch-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME knx-telemetry-batch COMMAND avic-knx-telemetry-batch-tests)

  add_executable(avic-knx-telemetry-publisher-tests
    tests/test_telemetry_publisher.c src/telemetry_publisher.c src/telemetry_batch.c)
  target_include_directories(avic-knx-telemetry-publisher-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src
    ${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1/include
    ${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1/transport)
  if(WIN32)
    target_link_libraries(avic-knx-telemetry-publisher-tests PRIVATE
      ${JANSSON_TARGET} avic_worker_named_pipe_client)
    if(MSVC)
      target_compile_options(avic-knx-telemetry-publisher-tests PRIVATE /W4 /WX)
    else()
      target_compile_options(avic-knx-telemetry-publisher-tests PRIVATE
        -Wall -Wextra -Wpedantic -Werror)
    endif()
  elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    target_link_libraries(avic-knx-telemetry-publisher-tests PRIVATE
      ${JANSSON_TARGET} avic_worker_uds_client)
    target_compile_options(avic-knx-telemetry-publisher-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME knx-telemetry-publisher COMMAND avic-knx-telemetry-publisher-tests)

  if(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    add_executable(avic-knx-telemetry-e2e-tests
      tests/test_telemetry_publisher_e2e.c
      src/telemetry_publisher.c src/telemetry_batch.c)
    target_include_directories(avic-knx-telemetry-e2e-tests PRIVATE
      ${CMAKE_CURRENT_SOURCE_DIR}/src
      ${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1/include
      ${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1/transport)
    target_link_libraries(avic-knx-telemetry-e2e-tests PRIVATE
      ${JANSSON_TARGET} avic_worker_uds_client)
    target_compile_options(avic-knx-telemetry-e2e-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
    add_test(NAME knx-telemetry-publisher-uds-e2e
      COMMAND avic-knx-telemetry-e2e-tests)
  endif()

  if(CMAKE_SYSTEM_NAME STREQUAL "Linux" OR WIN32)
    add_executable(avic-knx-tunneling-transport-e2e-tests
      tests/test_tunneling_transport_e2e.c src/tunneling_transport.c)
    target_include_directories(avic-knx-tunneling-transport-e2e-tests PRIVATE
      ${CMAKE_CURRENT_SOURCE_DIR}/src)
    target_link_libraries(avic-knx-tunneling-transport-e2e-tests PRIVATE
      avic-knx-codec)
    if(WIN32)
      target_link_libraries(avic-knx-tunneling-transport-e2e-tests PRIVATE ws2_32)
    else()
      find_package(Threads REQUIRED)
      target_link_libraries(avic-knx-tunneling-transport-e2e-tests PRIVATE Threads::Threads)
    endif()
    if(MSVC)
      target_compile_options(avic-knx-tunneling-transport-e2e-tests PRIVATE /W4 /WX)
    else()
      target_compile_options(avic-knx-tunneling-transport-e2e-tests PRIVATE
        -Wall -Wextra -Wpedantic -Werror)
    endif()
    add_test(NAME knx-tunneling-transport-simulator-e2e
      COMMAND avic-knx-tunneling-transport-e2e-tests)
  endif()
endif()

option(AVIC_ENABLE_SANITIZERS "Enable AddressSanitizer and UndefinedBehaviorSanitizer" OFF)
if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
  foreach(target avic-knx-codec avic-knx-c-worker avic-knx-codec-tests avic-knx-telemetry-batch-tests avic-knx-telemetry-publisher-tests avic-knx-telemetry-e2e-tests avic-knx-tunneling-transport-e2e-tests)
    if(TARGET ${target})
      target_compile_options(${target} PRIVATE -fsanitize=address,undefined -fno-omit-frame-pointer)
      target_link_options(${target} PRIVATE -fsanitize=address,undefined)
    endif()
  endforeach()
endif()

install(TARGETS avic-knx-codec ARCHIVE DESTINATION lib)
install(TARGETS avic-knx-c-worker RUNTIME DESTINATION bin)
install(FILES src/knxnetip_codec.h DESTINATION include)
