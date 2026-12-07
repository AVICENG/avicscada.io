cmake_minimum_required(VERSION 3.20)
project(avic_bacnet_c_worker VERSION 0.1.0 LANGUAGES C)
include(CTest)

# Reuse the single protocol-agnostic Worker Data Plane v1 SDK.
# BACnet must not fork the frame codec or implement a private transport.
add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1
  ${CMAKE_CURRENT_BINARY_DIR}/worker-data-plane-v1)

# AVAQ is the dedicated Station <-> Worker acquisition lane; AVWK remains
# telemetry-only and must not be reused for acquisition commands/results.
add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../avaq-sdk-v1
  ${CMAKE_CURRENT_BINARY_DIR}/avaq-sdk-v1)

include(FetchContent)
set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)

set(BACNET_STACK_BUILD_APPS OFF CACHE BOOL "Disable upstream demo applications" FORCE)
set(BAC_ROUTING OFF CACHE BOOL "Disable router-only address provider" FORCE)
set(BACDL_BIP ON CACHE BOOL "Enable BACnet/IP" FORCE)
set(BACDL_BIP6 OFF CACHE BOOL "Disable BACnet/IPv6 in first worker" FORCE)
set(BACDL_MSTP OFF CACHE BOOL "Disable MS/TP in BACnet/IP worker" FORCE)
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

add_executable(avic-bacnet-c-worker src/main.c src/value_codec.c src/telemetry_batch.c src/telemetry_publisher.c src/avic_bacnet_avaq_contract_v1.c src/bacnet_read_transaction_v1.c)
target_link_libraries(avic-bacnet-c-worker PRIVATE
  bacnet-stack
  ${JANSSON_TARGET}
  avic_worker_data_v1
  avic_worker_retry
  avic_avaq_v1)
if(WIN32)
  target_link_libraries(avic-bacnet-c-worker PRIVATE avic_worker_named_pipe_client)
elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
  target_link_libraries(avic-bacnet-c-worker PRIVATE avic_worker_uds_client)
else()
  message(FATAL_ERROR "BACnet/IP Worker Data Plane v1 supports Linux and Windows only")
endif()
if(WIN32)
  target_link_libraries(avic-bacnet-c-worker PRIVATE Rpcrt4)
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
  add_executable(avic-bacnet-avaq-contract-tests
    tests/test_avaq_contract.c
    src/avic_bacnet_avaq_contract_v1.c)
  target_link_libraries(avic-bacnet-avaq-contract-tests PRIVATE ${JANSSON_TARGET})
  target_include_directories(avic-bacnet-avaq-contract-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  if(MSVC)
    target_compile_options(avic-bacnet-avaq-contract-tests PRIVATE /W4 /WX)
    target_compile_definitions(avic-bacnet-avaq-contract-tests PRIVATE _CRT_SECURE_NO_WARNINGS)
  else()
    target_compile_options(avic-bacnet-avaq-contract-tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME bacnet-avaq-contract COMMAND avic-bacnet-avaq-contract-tests)

  add_executable(avic-bacnet-acquisition-queue-tests
    tests/test_acquisition_queue.c
    src/bacnet_acquisition_queue_v1.c)
  target_include_directories(avic-bacnet-acquisition-queue-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  target_link_libraries(avic-bacnet-acquisition-queue-tests PRIVATE ${JANSSON_TARGET})
  if(MSVC)
    target_compile_options(avic-bacnet-acquisition-queue-tests PRIVATE /W4 /WX)
    target_compile_definitions(avic-bacnet-acquisition-queue-tests PRIVATE _CRT_SECURE_NO_WARNINGS)
  else()
    target_compile_options(avic-bacnet-acquisition-queue-tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME bacnet-acquisition-queue COMMAND avic-bacnet-acquisition-queue-tests)

  add_executable(avic-bacnet-read-transaction-tests
    tests/test_read_transaction.c
    src/bacnet_read_transaction_v1.c)
  target_include_directories(avic-bacnet-read-transaction-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  if(MSVC)
    target_compile_options(avic-bacnet-read-transaction-tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic-bacnet-read-transaction-tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME bacnet-read-transaction COMMAND avic-bacnet-read-transaction-tests)

  add_executable(avic-bacnet-value-codec-tests
    tests/test_value_codec.c
    src/value_codec.c)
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
endif()

install(TARGETS avic-bacnet-c-worker RUNTIME DESTINATION bin)
