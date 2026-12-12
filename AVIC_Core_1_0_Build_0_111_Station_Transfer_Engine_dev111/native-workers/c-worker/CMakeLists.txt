cmake_minimum_required(VERSION 3.20)
project(avic_modbus_c_workers VERSION 0.2.0 LANGUAGES C)
add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1 ${CMAKE_CURRENT_BINARY_DIR}/worker-data-plane-v1)
include(CTest)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)

find_package(PkgConfig QUIET)
if(PkgConfig_FOUND)
  pkg_check_modules(LIBMODBUS QUIET IMPORTED_TARGET libmodbus)
  pkg_check_modules(JANSSON QUIET IMPORTED_TARGET jansson)
endif()

if(NOT TARGET PkgConfig::LIBMODBUS)
  find_path(LIBMODBUS_INCLUDE_DIR modbus.h REQUIRED)
  find_library(LIBMODBUS_LIBRARY NAMES modbus libmodbus REQUIRED)
  add_library(libmodbus_external UNKNOWN IMPORTED)
  set_target_properties(libmodbus_external PROPERTIES
    IMPORTED_LOCATION "${LIBMODBUS_LIBRARY}"
    INTERFACE_INCLUDE_DIRECTORIES "${LIBMODBUS_INCLUDE_DIR}")
  set(LIBMODBUS_TARGET libmodbus_external)
else()
  set(LIBMODBUS_TARGET PkgConfig::LIBMODBUS)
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

function(avic_add_modbus_worker target_name transport_definition)
  add_executable(${target_name} src/main.c src/telemetry_publisher.c src/serial_rtu.c)
  target_include_directories(${target_name} PRIVATE src ../worker-data-plane-v1/include ../worker-data-plane-v1/transport)
  target_compile_definitions(${target_name} PRIVATE ${transport_definition}=1)
  target_link_libraries(${target_name} PRIVATE ${LIBMODBUS_TARGET} ${JANSSON_TARGET} avic_worker_data_v1 avic_worker_retry)
  if(WIN32)
    target_link_libraries(${target_name} PRIVATE avic_worker_named_pipe_client)
  elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    target_link_libraries(${target_name} PRIVATE avic_worker_uds_client)
  else()
    message(FATAL_ERROR "Modbus Worker Data Plane v1 supports Linux and Windows only")
  endif()
  if(WIN32)
    target_link_libraries(${target_name} PRIVATE Rpcrt4 ws2_32)
    if(MINGW)
      target_link_options(${target_name} PRIVATE -static -static-libgcc)
    endif()
  else()
    find_library(UUID_LIBRARY NAMES uuid REQUIRED)
    target_link_libraries(${target_name} PRIVATE ${UUID_LIBRARY})
  endif()

  if(MSVC)
    target_compile_options(${target_name} PRIVATE /W4 /WX)
  else()
    target_compile_options(${target_name} PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()

  if(AVIC_ENABLE_SANITIZERS)
    if(CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
      target_compile_options(${target_name} PRIVATE
        -fsanitize=address,undefined -fno-omit-frame-pointer)
      target_link_options(${target_name} PRIVATE
        -fsanitize=address,undefined)
    else()
      message(FATAL_ERROR "AVIC_ENABLE_SANITIZERS requires GCC or Clang")
    endif()
  endif()
endfunction()

option(AVIC_ENABLE_SANITIZERS "Enable AddressSanitizer and UndefinedBehaviorSanitizer" OFF)

# Each transport is a separate process with a compile-time protocol boundary.
# Shared C source does not imply a shared executable or runtime profile.
avic_add_modbus_worker(avic-modbus-tcp-c-worker AVIC_MODBUS_TCP_ONLY)
avic_add_modbus_worker(avic-modbus-rtu-c-worker AVIC_MODBUS_RTU_ONLY)

install(TARGETS avic-modbus-tcp-c-worker avic-modbus-rtu-c-worker
  RUNTIME DESTINATION bin)

if(BUILD_TESTING)
  add_executable(avic-modbus-telemetry-publisher-tests
    tests/test_telemetry_publisher.c
    src/telemetry_publisher.c)
  target_include_directories(avic-modbus-telemetry-publisher-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src
    ${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1/include
    ${CMAKE_CURRENT_SOURCE_DIR}/../worker-data-plane-v1/transport)
  if(WIN32)
    target_link_libraries(avic-modbus-telemetry-publisher-tests PRIVATE
      ${JANSSON_TARGET} avic_worker_named_pipe_client)
    if(MSVC)
      target_compile_options(avic-modbus-telemetry-publisher-tests PRIVATE /W4 /WX)
    else()
      target_compile_options(avic-modbus-telemetry-publisher-tests PRIVATE
        -Wall -Wextra -Wpedantic -Werror)
    endif()
  elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    target_link_libraries(avic-modbus-telemetry-publisher-tests PRIVATE
      ${JANSSON_TARGET} avic_worker_uds_client)
    target_compile_options(avic-modbus-telemetry-publisher-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  if(AVIC_ENABLE_SANITIZERS AND CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic-modbus-telemetry-publisher-tests PRIVATE
      -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-modbus-telemetry-publisher-tests PRIVATE
      -fsanitize=address,undefined)
  endif()
  add_test(NAME modbus-telemetry-publisher
    COMMAND avic-modbus-telemetry-publisher-tests)

  add_executable(avic-modbus-serial-rtu-tests
    tests/test_serial_rtu.c
    src/serial_rtu.c)
  target_include_directories(avic-modbus-serial-rtu-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src)
  if(WIN32)
    if(MSVC)
      target_compile_options(avic-modbus-serial-rtu-tests PRIVATE /W4 /WX)
    else()
      target_compile_options(avic-modbus-serial-rtu-tests PRIVATE
        -Wall -Wextra -Wpedantic -Werror)
    endif()
  else()
    find_package(Threads REQUIRED)
    target_link_libraries(avic-modbus-serial-rtu-tests PRIVATE Threads::Threads)
    target_compile_options(avic-modbus-serial-rtu-tests PRIVATE
      -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME modbus-serial-rtu-inherited-handle
    COMMAND avic-modbus-serial-rtu-tests)
endif()


# Deterministic protocol simulator for local and CI integration exercises.
# It is intentionally a Linux-only development utility, not a production Worker.
if(CMAKE_SYSTEM_NAME STREQUAL "Linux")
  add_executable(avic-modbus-tcp-simulator tests/modbus_tcp_simulator.c)
  target_link_libraries(avic-modbus-tcp-simulator PRIVATE ${LIBMODBUS_TARGET})
  target_compile_options(avic-modbus-tcp-simulator PRIVATE -Wall -Wextra -Wpedantic -Werror)

  find_library(AVIC_TEST_UUID_LIBRARY NAMES uuid REQUIRED)
  add_executable(avic-modbus-discovery-ipc-tests tests/test_discovery_ipc.c)
  target_link_libraries(avic-modbus-discovery-ipc-tests PRIVATE ${JANSSON_TARGET} ${AVIC_TEST_UUID_LIBRARY} ${LIBMODBUS_TARGET})
  target_compile_options(avic-modbus-discovery-ipc-tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  add_test(NAME modbus-tcp-simulator-discovery-ipc
    COMMAND avic-modbus-discovery-ipc-tests
      $<TARGET_FILE:avic-modbus-tcp-c-worker>
      $<TARGET_FILE:avic-modbus-tcp-simulator>)
  set_tests_properties(modbus-tcp-simulator-discovery-ipc PROPERTIES TIMEOUT 20)
endif()

# Compiled-worker lifecycle acceptance is exercised by Rust Host tests.
