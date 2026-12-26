cmake_minimum_required(VERSION 3.20)
project(avic_bacnet_c_worker VERSION 0.1.0 LANGUAGES C)
include(CTest)

# Reuse the single protocol-agnostic Worker Data Plane v1 SDK.
# BACnet must not fork the frame codec or implement a private transport.
add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1
  ${CMAKE_CURRENT_BINARY_DIR}/worker-data-plane-v1)

include(FetchContent)
set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)

set(BACNET_STACK_BUILD_APPS OFF CACHE BOOL "Disable upstream demo applications" FORCE)
set(BAC_ROUTING OFF CACHE BOOL "Disable router-only address provider" FORCE)
set(BACDL_BIP ON CACHE BOOL "Enable BACnet/IP" FORCE)
set(BACDL_BIP6 OFF CACHE BOOL "Disable BACnet/IPv6 in first worker" FORCE)
set(BACDL_MSTP ON CACHE BOOL "Enable MS/TP link layer in the shared BACnet worker" FORCE)
set(BACDL_BSC OFF CACHE BOOL "Disable BACnet/SC until TLS design" FORCE)
set(BACDL_ZIGBEE OFF CACHE BOOL "Disable Zigbee datalink" FORCE)
set(BACDL_ETHERNET OFF CACHE BOOL "Disable raw Ethernet datalink" FORCE)
set(BACDL_ARCNET OFF CACHE BOOL "Disable ARCNET datalink" FORCE)

FetchContent_Declare(
  bacnet_stack
  GIT_REPOSITORY https://github.com/bacnet-stack/bacnet-stack.git
  GIT_TAG 45f9831996f1a17504a790da91a4113f2974595c
  GIT_SHALLOW FALSE
)
FetchContent_MakeAvailable(bacnet_stack)

# The Supervisor owns the serial handle. Do not link platform dlmstp/rs485
# implementations that open and close a device path; use the generic
# single-thread dlmstp core with AVIC's inherited-handle adapter.
if(TARGET bacnet-stack)
  get_target_property(_bacnet_stack_sources bacnet-stack SOURCES)
  list(FILTER _bacnet_stack_sources EXCLUDE REGEX
    "ports/(linux|win32)/(dlmstp|rs485)\\.(c|h)")
  list(FILTER _bacnet_stack_sources EXCLUDE REGEX
    "ports/linux/termios2\\.h")
  set_property(TARGET bacnet-stack PROPERTY SOURCES "${_bacnet_stack_sources}")
  target_sources(bacnet-stack PRIVATE
    "${bacnet_stack_SOURCE_DIR}/src/bacnet/datalink/dlmstp.c"
    "${CMAKE_CURRENT_SOURCE_DIR}/src/mstp/dlmstp_cleanup_compat.c")
endif()

# Build the IP and MS/TP protocol components into the single BACnet worker.
# The shared Network Layer owns port registration, inbound dispatch and
# Station-originated direct/routed egress across the live IP/MS/TP sessions.
# Keep upstream BAC_ROUTING disabled: AVIC's Rust Station and this C Network
# Layer are the single routing authority.
if(TARGET bacnet-stack)
  target_compile_definitions(bacnet-stack PUBLIC BACDL_MULTIPLE=1)
endif()

# Patch the pinned stack's segmented ACK and shared Network Layer send paths.
include(${CMAKE_CURRENT_SOURCE_DIR}/cmake/ApplyBacnetSegmentedAckPatch.cmake)
include(${CMAKE_CURRENT_SOURCE_DIR}/cmake/ApplyBacnetNetworkLayerSendPatch.cmake)
include(${CMAKE_CURRENT_SOURCE_DIR}/cmake/ApplyBacnetScheduleStringValuePatch.cmake)

if(BUILD_TESTING AND TARGET bacnet-stack)
  target_compile_definitions(bacnet-stack PRIVATE AVIC_SEGMENTED_ACK_TESTING=1)
endif()

# The upstream fixed-size BACNET_CHARACTER_STRING defaults to MAX_APDU - 6
# (1470 bytes for BACnet/IP). Learn must also decode longer Object_Name and
# Description values returned by segmented RPM responses. Keep the definition
# PUBLIC so the worker and the stack compile the shared structure identically.
if(TARGET bacnet-stack)
  target_compile_definitions(bacnet-stack PUBLIC MAX_CHARACTER_STRING_BYTES=4096)
endif()

if(UNIX AND NOT APPLE AND TARGET bacnet-stack)
  # Steve Karg's Linux port uses timezone and tm_gmtoff from glibc misc APIs.
  target_compile_definitions(bacnet-stack PRIVATE _DEFAULT_SOURCE)
endif()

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

add_library(avic_bacnet_network_ports STATIC
  src/bacnet_network_ports.c
  src/bacnet_network_layer.c)
target_include_directories(avic_bacnet_network_ports PUBLIC
  ${CMAKE_CURRENT_SOURCE_DIR}/src)
target_link_libraries(avic_bacnet_network_ports PUBLIC bacnet-stack)

add_library(avic_bacnet_mstp_config STATIC src/mstp/mstp_config.c)
target_include_directories(avic_bacnet_mstp_config PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/src/mstp)
add_library(avic_bacnet_mstp_serial_hal STATIC src/mstp/mstp_serial_hal.c)
target_include_directories(avic_bacnet_mstp_serial_hal PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/src/mstp)
target_link_libraries(avic_bacnet_mstp_serial_hal PUBLIC avic_bacnet_mstp_config)
add_library(avic_bacnet_mstp_dlmstp_port STATIC
  src/mstp/mstp_dlmstp_port.c)
target_include_directories(avic_bacnet_mstp_dlmstp_port PUBLIC
  ${CMAKE_CURRENT_SOURCE_DIR}/src/mstp
  ${bacnet_stack_SOURCE_DIR}/src)
target_link_libraries(avic_bacnet_mstp_dlmstp_port PUBLIC
  avic_bacnet_mstp_serial_hal bacnet-stack)

add_library(avic_bacnet_network_links STATIC
  src/bacnet_network_link.c)
target_include_directories(avic_bacnet_network_links PUBLIC
  ${CMAKE_CURRENT_SOURCE_DIR}/src
  ${CMAKE_CURRENT_SOURCE_DIR}/src/mstp)
target_link_libraries(avic_bacnet_network_links PUBLIC
  bacnet-stack avic_bacnet_mstp_dlmstp_port)
if(MSVC)
  target_compile_options(avic_bacnet_network_links PRIVATE /W4 /WX)
else()
  target_compile_options(avic_bacnet_network_links PRIVATE
    -Wall -Wextra -Wpedantic -Werror)
endif()

add_executable(avic-bacnet-c-worker src/main.c src/bacnet_client_cov_registry.c src/bacnet_status_flags.c src/bacnet_server_device_service.c src/bacnet_server_object_service.c src/value_codec.c src/bacnet_server_cov_apdu.c src/bacnet_server_cov_transport.c src/bacnet_server_cov_worker.c src/bacnet_server_cov_value_codec.c src/bacnet_server_cov_lease_codec.c src/bacnet_server_cov_service.c src/bacnet_rpm_plan.c src/bacnet_schedule_plan.c src/bacnet_schedule_wire.c src/bacnet_server_file_apdu.c src/bacnet_server_file_rpc.c src/bacnet_server_file_service.c src/bacnet_server_value_codec.c src/bacnet_server_read_range.c src/telemetry_batch.c src/telemetry_publisher.c)
target_link_libraries(avic-bacnet-c-worker PRIVATE
  bacnet-stack
  ${JANSSON_TARGET}
  avic_worker_data_v1
  avic_worker_retry
  avic_bacnet_mstp_dlmstp_port
  avic_bacnet_network_ports
  avic_bacnet_network_links)
if(WIN32)
  target_link_libraries(avic-bacnet-c-worker PRIVATE avic_worker_named_pipe_client)
elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
  target_link_libraries(avic-bacnet-c-worker PRIVATE avic_worker_uds_client)
else()
  message(FATAL_ERROR "BACnet/IP Worker Data Plane v1 supports Linux and Windows only")
endif()
if(WIN32)
  target_link_libraries(avic-bacnet-c-worker PRIVATE Rpcrt4 Ws2_32)
else()
  find_library(UUID_LIBRARY NAMES uuid REQUIRED)
  target_link_libraries(avic-bacnet-c-worker PRIVATE ${UUID_LIBRARY})
endif()

if(MSVC)
  target_compile_options(avic-bacnet-c-worker PRIVATE /W4 /WX)
  target_compile_definitions(avic-bacnet-c-worker PRIVATE _CRT_SECURE_NO_WARNINGS)
else()
  target_compile_options(avic-bacnet-c-worker PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()

option(AVIC_ENABLE_SANITIZERS "Enable AddressSanitizer and UndefinedBehaviorSanitizer" OFF)
if(AVIC_ENABLE_SANITIZERS)
  if(CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-c-worker PRIVATE -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-c-worker PRIVATE -fsanitize=address,undefined)
    if(TARGET bacnet-stack)
      target_compile_options(bacnet-stack PRIVATE -fsanitize=address,undefined -fno-omit-frame-pointer)
    endif()
  else()
    message(FATAL_ERROR "AVIC_ENABLE_SANITIZERS requires GCC or Clang")
  endif()
endif()


if(BUILD_TESTING)
  add_executable(avic-bacnet-source-address-tests
    tests/test_bacnet_source_address.c)
  target_include_directories(avic-bacnet-source-address-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-source-address-tests PRIVATE bacnet-stack)
  if(MSVC)
    target_compile_options(avic-bacnet-source-address-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-source-address-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-source-address-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-source-address-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-source-address
    COMMAND avic-bacnet-source-address-tests)

  add_executable(avic-bacnet-network-ports-tests
    tests/test_bacnet_network_ports.c)
  target_link_libraries(avic-bacnet-network-ports-tests PRIVATE
    avic_bacnet_network_ports)
  add_executable(avic-bacnet-network-layer-tests
    tests/test_bacnet_network_layer.c)
  target_link_libraries(avic-bacnet-network-layer-tests PRIVATE
    avic_bacnet_network_ports)
  if(MSVC)
    target_compile_options(avic-bacnet-network-layer-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-network-layer-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME bacnet-network-layer
    COMMAND avic-bacnet-network-layer-tests)
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-network-layer-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-network-layer-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  if(MSVC)
    target_compile_options(avic-bacnet-network-ports-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-network-ports-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME bacnet-network-ports
    COMMAND avic-bacnet-network-ports-tests)

  add_executable(avic-bacnet-client-cov-registry-tests
    tests/test_bacnet_client_cov_registry.c
    src/bacnet_client_cov_registry.c)
  target_include_directories(avic-bacnet-client-cov-registry-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-client-cov-registry-tests PRIVATE bacnet-stack)
  if(MSVC)
    target_compile_options(avic-bacnet-client-cov-registry-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-client-cov-registry-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-client-cov-registry-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-client-cov-registry-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-client-cov-registry
    COMMAND avic-bacnet-client-cov-registry-tests)

  add_executable(avic-bacnet-value-codec-tests
    tests/test_value_codec.c
    src/bacnet_status_flags.c
    src/value_codec.c
    src/bacnet_server_value_codec.c)
  target_link_libraries(avic-bacnet-value-codec-tests PRIVATE
    bacnet-stack ${JANSSON_TARGET})
  target_include_directories(avic-bacnet-value-codec-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  if(MSVC)
    target_compile_options(avic-bacnet-value-codec-tests PRIVATE /W4 /WX)
    target_compile_definitions(avic-bacnet-value-codec-tests PRIVATE _CRT_SECURE_NO_WARNINGS)
  else()
    target_compile_options(avic-bacnet-value-codec-tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-value-codec-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-value-codec-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-value-codec COMMAND avic-bacnet-value-codec-tests)
  set_tests_properties(bacnet-value-codec PROPERTIES TIMEOUT 45)

  add_executable(avic-bacnet-object-type-metadata-tests
    tests/test_object_type_metadata.c)
  target_include_directories(avic-bacnet-object-type-metadata-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  if(MSVC)
    target_compile_options(avic-bacnet-object-type-metadata-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-object-type-metadata-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME bacnet-object-type-metadata
    COMMAND avic-bacnet-object-type-metadata-tests)

  add_executable(avic-bacnet-segmented-ack-tests
    tests/test_bacnet_segmented_ack.c)
  target_include_directories(avic-bacnet-segmented-ack-tests PRIVATE
    ${bacnet_stack_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-segmented-ack-tests PRIVATE
    avic_bacnet_mstp_dlmstp_port)
  if(MSVC)
    target_compile_options(avic-bacnet-segmented-ack-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-segmented-ack-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-segmented-ack-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-segmented-ack-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-segmented-ack COMMAND avic-bacnet-segmented-ack-tests)

  add_executable(avic-bacnet-rpm-plan-tests
    tests/test_bacnet_rpm_plan.c
    src/bacnet_rpm_plan.c)
  target_include_directories(avic-bacnet-rpm-plan-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  if(MSVC)
    target_compile_options(avic-bacnet-rpm-plan-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-rpm-plan-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME bacnet-rpm-plan COMMAND avic-bacnet-rpm-plan-tests)

  add_executable(avic-bacnet-schedule-wire-tests
    tests/test_bacnet_schedule_wire.c
    src/bacnet_schedule_wire.c
    src/value_codec.c)
  target_include_directories(avic-bacnet-schedule-wire-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-schedule-wire-tests PRIVATE
    bacnet-stack ${JANSSON_TARGET})
  if(MSVC)
    target_compile_options(avic-bacnet-schedule-wire-tests PRIVATE /W4 /WX)
    target_compile_definitions(avic-bacnet-schedule-wire-tests PRIVATE _CRT_SECURE_NO_WARNINGS)
  else()
    target_compile_options(avic-bacnet-schedule-wire-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-schedule-wire-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-schedule-wire-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-schedule-wire COMMAND avic-bacnet-schedule-wire-tests)

  add_executable(avic-bacnet-schedule-plan-tests
    tests/test_bacnet_schedule_plan.c
    src/bacnet_schedule_plan.c)
  target_include_directories(avic-bacnet-schedule-plan-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  if(MSVC)
    target_compile_options(avic-bacnet-schedule-plan-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-schedule-plan-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-schedule-plan-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-schedule-plan-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-schedule-plan COMMAND avic-bacnet-schedule-plan-tests)

  add_executable(avic-bacnet-schedule-string-value-tests
    tests/test_bacnet_schedule_string_value.c)
  target_link_libraries(avic-bacnet-schedule-string-value-tests PRIVATE bacnet-stack)
  if(MSVC)
    target_compile_options(avic-bacnet-schedule-string-value-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-schedule-string-value-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-schedule-string-value-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-schedule-string-value-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-schedule-string-value
    COMMAND avic-bacnet-schedule-string-value-tests)

  add_executable(avic-bacnet-telemetry-batch-tests
    tests/test_telemetry_batch.c
    src/telemetry_batch.c)
  target_link_libraries(avic-bacnet-telemetry-batch-tests PRIVATE ${JANSSON_TARGET})
  target_include_directories(avic-bacnet-telemetry-batch-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  if(MSVC)
    target_compile_options(avic-bacnet-telemetry-batch-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-telemetry-batch-tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-telemetry-batch-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-telemetry-batch-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-telemetry-batch COMMAND avic-bacnet-telemetry-batch-tests)

  add_executable(avic-bacnet-telemetry-publisher-tests
    tests/test_telemetry_publisher.c
    src/telemetry_publisher.c
    src/telemetry_batch.c)
  target_include_directories(avic-bacnet-telemetry-publisher-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src
    ${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1/include
    ${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1/transport)
  if(WIN32)
    target_link_libraries(avic-bacnet-telemetry-publisher-tests PRIVATE
      ${JANSSON_TARGET} avic_worker_named_pipe_client)
    if(MSVC)
      target_compile_options(avic-bacnet-telemetry-publisher-tests PRIVATE /W4 /WX)
    else()
      target_compile_options(avic-bacnet-telemetry-publisher-tests PRIVATE
        -Wall -Wextra -Wpedantic -Werror)
    endif()
  elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    target_link_libraries(avic-bacnet-telemetry-publisher-tests PRIVATE
      ${JANSSON_TARGET} avic_worker_uds_client)
    target_compile_options(avic-bacnet-telemetry-publisher-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-telemetry-publisher-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-telemetry-publisher-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-telemetry-publisher COMMAND avic-bacnet-telemetry-publisher-tests)

  add_executable(avic-bacnet-server-cov-lease-codec-tests
    tests/test_bacnet_server_cov_lease_codec.c
    src/bacnet_server_cov_lease_codec.c
    src/bacnet_server_cov_value_codec.c)
  target_include_directories(avic-bacnet-server-cov-lease-codec-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-server-cov-lease-codec-tests PRIVATE
    bacnet-stack ${JANSSON_TARGET})
  if(WIN32)
    target_link_libraries(avic-bacnet-server-cov-lease-codec-tests PRIVATE Ws2_32)
  endif()
  if(MSVC)
    target_compile_options(avic-bacnet-server-cov-lease-codec-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-server-cov-lease-codec-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-server-cov-lease-codec-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-server-cov-lease-codec-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-server-cov-lease-codec
    COMMAND avic-bacnet-server-cov-lease-codec-tests)

  add_executable(avic-bacnet-server-cov-value-codec-tests
    tests/test_bacnet_server_cov_value_codec.c
    src/bacnet_server_cov_value_codec.c)
  target_include_directories(avic-bacnet-server-cov-value-codec-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-server-cov-value-codec-tests PRIVATE
    bacnet-stack ${JANSSON_TARGET})
  if(MSVC)
    target_compile_options(avic-bacnet-server-cov-value-codec-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-server-cov-value-codec-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-server-cov-value-codec-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-server-cov-value-codec-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-server-cov-value-codec
    COMMAND avic-bacnet-server-cov-value-codec-tests)

  add_executable(avic-bacnet-server-cov-apdu-tests
    tests/test_bacnet_server_cov_apdu.c
    src/bacnet_server_cov_apdu.c)
  target_include_directories(avic-bacnet-server-cov-apdu-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-server-cov-apdu-tests PRIVATE bacnet-stack)
  if(MSVC)
    target_compile_options(avic-bacnet-server-cov-apdu-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-server-cov-apdu-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-server-cov-apdu-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-server-cov-apdu-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-server-cov-apdu
    COMMAND avic-bacnet-server-cov-apdu-tests)

  add_executable(avic-bacnet-server-cov-transport-tests
    tests/test_bacnet_server_cov_transport.c
    src/bacnet_server_cov_transport.c
    src/bacnet_server_cov_apdu.c)
  target_include_directories(avic-bacnet-server-cov-transport-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_compile_definitions(avic-bacnet-server-cov-transport-tests PRIVATE
    AVIC_BACNET_COV_TRANSPORT_TESTING=1)
  target_link_libraries(avic-bacnet-server-cov-transport-tests PRIVATE bacnet-stack)
  if(MSVC)
    target_compile_options(avic-bacnet-server-cov-transport-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-server-cov-transport-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-server-cov-transport-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-server-cov-transport-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-server-cov-transport
    COMMAND avic-bacnet-server-cov-transport-tests)

  # Exercise the production COV lease pump with a scripted Station RPC
  # boundary. A failed terminal settlement must remain queued and block the
  # next claim until the exact delivery is durably acknowledged.
  add_executable(avic-bacnet-server-cov-worker-tests
    tests/test_bacnet_server_cov_worker.c
    src/bacnet_server_cov_worker.c
    src/bacnet_server_cov_transport.c
    src/bacnet_server_cov_apdu.c
    src/bacnet_server_cov_lease_codec.c
    src/bacnet_server_cov_value_codec.c)
  target_include_directories(avic-bacnet-server-cov-worker-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_compile_definitions(avic-bacnet-server-cov-worker-tests PRIVATE
    AVIC_BACNET_COV_TRANSPORT_TESTING=1)
  target_link_libraries(avic-bacnet-server-cov-worker-tests PRIVATE
    bacnet-stack ${JANSSON_TARGET})
  if(MSVC)
    target_compile_options(avic-bacnet-server-cov-worker-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-server-cov-worker-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-server-cov-worker-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-server-cov-worker-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-server-cov-worker
    COMMAND avic-bacnet-server-cov-worker-tests)

  add_executable(avic-bacnet-server-read-range-tests
    tests/test_bacnet_server_read_range.c
    src/bacnet_server_read_range.c)
  target_include_directories(avic-bacnet-server-read-range-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-server-read-range-tests PRIVATE
    bacnet-stack ${JANSSON_TARGET})
  if(MSVC)
    target_compile_options(avic-bacnet-server-read-range-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-server-read-range-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-server-read-range-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-server-read-range-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-server-read-range
    COMMAND avic-bacnet-server-read-range-tests)

  add_executable(avic-bacnet-server-file-apdu-tests
    tests/test_bacnet_server_file_apdu.c
    src/bacnet_server_file_apdu.c)
  target_include_directories(avic-bacnet-server-file-apdu-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-server-file-apdu-tests PRIVATE bacnet-stack)
  if(MSVC)
    target_compile_options(avic-bacnet-server-file-apdu-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-server-file-apdu-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-server-file-apdu-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-server-file-apdu-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-server-file-apdu
    COMMAND avic-bacnet-server-file-apdu-tests)

  add_executable(avic-bacnet-server-value-codec-tests
    tests/test_bacnet_server_value_codec.c
    src/bacnet_server_value_codec.c)
  target_include_directories(avic-bacnet-server-value-codec-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-server-value-codec-tests PRIVATE
    bacnet-stack ${JANSSON_TARGET})
  if(MSVC)
    target_compile_options(avic-bacnet-server-value-codec-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-server-value-codec-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-server-value-codec-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-server-value-codec-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-server-value-codec
    COMMAND avic-bacnet-server-value-codec-tests)

  add_executable(avic-bacnet-server-device-service-tests
    tests/test_bacnet_server_device_service.c)
  target_link_libraries(avic-bacnet-server-device-service-tests PRIVATE bacnet-stack)
  if(MSVC)
    target_compile_options(avic-bacnet-server-device-service-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-server-device-service-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-bacnet-server-device-service-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-server-device-service-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME bacnet-server-device-service
    COMMAND avic-bacnet-server-device-service-tests)

  if(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    add_executable(avic-bacnet-server-cov-udp-loopback-tests
      tests/test_bacnet_server_cov_udp_loopback.c
      src/bacnet_server_cov_transport.c
      src/bacnet_server_cov_apdu.c)
    target_include_directories(avic-bacnet-server-cov-udp-loopback-tests PRIVATE
      ${CMAKE_CURRENT_SOURCE_DIR}/src)
    target_link_libraries(avic-bacnet-server-cov-udp-loopback-tests PRIVATE
      bacnet-stack avic_bacnet_network_ports)
    target_compile_options(avic-bacnet-server-cov-udp-loopback-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
    if(AVIC_ENABLE_SANITIZERS)
      target_compile_options(avic-bacnet-server-cov-udp-loopback-tests PRIVATE
        -fsanitize=address,undefined -fno-omit-frame-pointer)
      target_link_options(avic-bacnet-server-cov-udp-loopback-tests PRIVATE
        -fsanitize=address,undefined)
    endif()
    add_test(NAME bacnet-server-cov-udp-loopback
      COMMAND avic-bacnet-server-cov-udp-loopback-tests)
  endif()

endif()

install(TARGETS avic-bacnet-c-worker RUNTIME DESTINATION bin)

option(AVIC_ENABLE_LIBFUZZER "Build BACnet libFuzzer targets (Clang only)" OFF)
if(AVIC_ENABLE_LIBFUZZER)
  if(NOT CMAKE_C_COMPILER_ID MATCHES "Clang")
    message(FATAL_ERROR "AVIC_ENABLE_LIBFUZZER requires Clang/libFuzzer")
  endif()
  if(NOT BUILD_TESTING)
    message(FATAL_ERROR "AVIC_ENABLE_LIBFUZZER requires BUILD_TESTING=ON")
  endif()

  if(TARGET bacnet-stack)
    target_compile_options(bacnet-stack PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
  endif()

  add_executable(avic-bacnet-value-codec-fuzz
    fuzz/fuzz_value_codec.c
    src/value_codec.c)
  target_include_directories(avic-bacnet-value-codec-fuzz PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-value-codec-fuzz PRIVATE
    bacnet-stack ${JANSSON_TARGET})
  target_compile_options(avic-bacnet-value-codec-fuzz PRIVATE
    -Wall -Wextra -Wpedantic -Werror
    -fsanitize=fuzzer,address,undefined -fno-omit-frame-pointer)
  target_link_options(avic-bacnet-value-codec-fuzz PRIVATE
    -fsanitize=fuzzer,address,undefined)

  add_executable(avic-bacnet-rpm-plan-fuzz
    fuzz/fuzz_bacnet_rpm_plan.c
    src/bacnet_rpm_plan.c)
  target_include_directories(avic-bacnet-rpm-plan-fuzz PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_compile_options(avic-bacnet-rpm-plan-fuzz PRIVATE
    -Wall -Wextra -Wpedantic -Werror
    -fsanitize=fuzzer,address,undefined -fno-omit-frame-pointer)
  target_link_options(avic-bacnet-rpm-plan-fuzz PRIVATE
    -fsanitize=fuzzer,address,undefined)
endif()

 
if(BUILD_TESTING)
  add_executable(avic_bacnet_mstp_serial_hal_tests tests/mstp/test_mstp_serial_hal.c)
  target_link_libraries(avic_bacnet_mstp_serial_hal_tests PRIVATE avic_bacnet_mstp_serial_hal)
  add_test(NAME avic_bacnet_mstp_serial_hal_tests COMMAND avic_bacnet_mstp_serial_hal_tests)

  add_executable(avic_bacnet_mstp_dlmstp_port_tests tests/mstp/test_mstp_dlmstp_port.c)
  target_include_directories(avic_bacnet_mstp_dlmstp_port_tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src/mstp ${bacnet_stack_SOURCE_DIR}/src)
  target_link_libraries(avic_bacnet_mstp_dlmstp_port_tests PRIVATE
    avic_bacnet_mstp_dlmstp_port bacnet-stack)
  add_test(NAME avic_bacnet_mstp_dlmstp_port_tests COMMAND avic_bacnet_mstp_dlmstp_port_tests)

  add_executable(avic_bacnet_mstp_config_tests tests/mstp/test_mstp_config.c)
  target_link_libraries(avic_bacnet_mstp_config_tests PRIVATE avic_bacnet_mstp_config)
  add_test(NAME avic_bacnet_mstp_config_tests COMMAND avic_bacnet_mstp_config_tests)

  foreach(_mstp_target
      avic_bacnet_mstp_serial_hal_tests
      avic_bacnet_mstp_dlmstp_port_tests
      avic_bacnet_mstp_config_tests)
    if(MSVC)
      target_compile_options(${_mstp_target} PRIVATE /W4 /WX)
      target_compile_definitions(${_mstp_target} PRIVATE _CRT_SECURE_NO_WARNINGS)
    else()
      target_compile_options(${_mstp_target} PRIVATE -Wall -Wextra -Wpedantic -Werror)
    endif()
  endforeach()
endif()
