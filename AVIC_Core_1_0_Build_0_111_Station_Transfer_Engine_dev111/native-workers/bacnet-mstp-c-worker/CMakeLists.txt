cmake_minimum_required(VERSION 3.20)
project(avic_bacnet_mstp_c_worker VERSION 0.1.0 LANGUAGES C)

include(CTest)
set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)

# The pinned upstream BACnet Stack is the sole MS/TP MAC, frame codec,
# RX/TX, token, retry, and NPDU authority. AVIC owns only the leased-port
# HAL and configuration at this layer. Never use upstream direct-open RS485.
include(FetchContent)
set(BACNET_STACK_BUILD_APPS OFF CACHE BOOL "Disable upstream demo applications" FORCE)
set(BAC_ROUTING OFF CACHE BOOL "Disable router-only address provider" FORCE)
set(BACDL_BIP OFF CACHE BOOL "Disable BACnet/IP in the MS/TP Worker" FORCE)
set(BACDL_BIP6 OFF CACHE BOOL "Disable BACnet/IPv6 in the MS/TP Worker" FORCE)
set(BACDL_MSTP ON CACHE BOOL "Enable BACnet MS/TP" FORCE)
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

# The upstream Linux/Windows port dlmstp.c and rs485.c own/open a device path,
# spawn their own threads, and close the descriptor. AVIC must not link them:
# Rust Supervisor is the sole serial-port owner. Use upstream's generic
# single-thread dlmstp.c and supply the RS485 callbacks from the AVIC adapter.
if(TARGET bacnet-stack)
  get_target_property(_bacnet_stack_sources bacnet-stack SOURCES)
  # Sources are generator expressions in upstream CMake, so filter by the
  # resolved relative source path rather than trying to remove absolute paths.
  list(FILTER _bacnet_stack_sources EXCLUDE REGEX
    "ports/(linux|win32)/(dlmstp|rs485)\\.(c|h)")
  list(FILTER _bacnet_stack_sources EXCLUDE REGEX
    "ports/linux/termios2\\.h")
  set_property(TARGET bacnet-stack PROPERTY SOURCES "${_bacnet_stack_sources}")
  target_sources(bacnet-stack PRIVATE
    "${bacnet_stack_SOURCE_DIR}/src/bacnet/datalink/dlmstp.c")
endif()
if(UNIX AND NOT APPLE AND TARGET bacnet-stack)
  target_compile_definitions(bacnet-stack PRIVATE _DEFAULT_SOURCE)
endif()

add_library(avic_bacnet_mstp_config STATIC src/mstp_config.c)
target_include_directories(avic_bacnet_mstp_config PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/src)
add_library(avic_bacnet_mstp_serial_hal STATIC src/mstp_serial_hal.c)
target_include_directories(avic_bacnet_mstp_serial_hal PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/src)
target_link_libraries(avic_bacnet_mstp_serial_hal PUBLIC avic_bacnet_mstp_config)
add_library(avic_bacnet_mstp_dlmstp_port STATIC src/mstp_dlmstp_port.c)
target_include_directories(avic_bacnet_mstp_dlmstp_port PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/src)
target_link_libraries(avic_bacnet_mstp_dlmstp_port PUBLIC avic_bacnet_mstp_serial_hal bacnet-stack)

add_executable(avic-bacnet-mstp-c-worker src/main.c)
target_link_libraries(avic-bacnet-mstp-c-worker PRIVATE
  avic_bacnet_mstp_dlmstp_port
  bacnet-stack)

if(MSVC)
  # The pinned upstream platform.h uses getenv() for its Windows timer
  # initialization; silence only that CRT deprecation in the adapter TU.
  target_compile_definitions(avic_bacnet_mstp_dlmstp_port PRIVATE _CRT_SECURE_NO_WARNINGS)
  target_compile_options(avic_bacnet_mstp_config PRIVATE /W4 /WX)
  target_compile_options(avic_bacnet_mstp_serial_hal PRIVATE /W4 /WX)
  target_compile_options(avic_bacnet_mstp_dlmstp_port PRIVATE /W4 /WX)
  target_compile_options(avic-bacnet-mstp-c-worker PRIVATE /W4 /WX)
else()
  target_compile_options(avic_bacnet_mstp_config PRIVATE -Wall -Wextra -Wpedantic -Werror)
  target_compile_options(avic_bacnet_mstp_serial_hal PRIVATE -Wall -Wextra -Wpedantic -Werror)
  target_compile_options(avic_bacnet_mstp_dlmstp_port PRIVATE -Wall -Wextra -Wpedantic -Werror)
  target_compile_options(avic-bacnet-mstp-c-worker PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()

if(BUILD_TESTING)
  add_executable(avic_bacnet_mstp_serial_hal_tests tests/test_mstp_serial_hal.c)
  target_link_libraries(avic_bacnet_mstp_serial_hal_tests PRIVATE avic_bacnet_mstp_serial_hal)
  if(MSVC)
    target_compile_options(avic_bacnet_mstp_serial_hal_tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic_bacnet_mstp_serial_hal_tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME avic_bacnet_mstp_serial_hal_tests COMMAND avic_bacnet_mstp_serial_hal_tests)

  add_executable(avic_bacnet_mstp_dlmstp_port_tests tests/test_mstp_dlmstp_port.c)
  target_link_libraries(avic_bacnet_mstp_dlmstp_port_tests PRIVATE avic_bacnet_mstp_dlmstp_port)
  if(MSVC)
    # The test includes upstream BACnet headers that reach platform.h/getenv().
    target_compile_definitions(avic_bacnet_mstp_dlmstp_port_tests PRIVATE _CRT_SECURE_NO_WARNINGS)
    target_compile_options(avic_bacnet_mstp_dlmstp_port_tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic_bacnet_mstp_dlmstp_port_tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME avic_bacnet_mstp_dlmstp_port_tests COMMAND avic_bacnet_mstp_dlmstp_port_tests)

  add_executable(avic_bacnet_mstp_config_tests tests/test_mstp_config.c)
  target_link_libraries(avic_bacnet_mstp_config_tests PRIVATE avic_bacnet_mstp_config)
  if(MSVC)
    target_compile_options(avic_bacnet_mstp_config_tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic_bacnet_mstp_config_tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME avic_bacnet_mstp_config_tests COMMAND avic_bacnet_mstp_config_tests)

  add_test(NAME avic_bacnet_mstp_worker_version COMMAND avic-bacnet-mstp-c-worker --version)
  add_test(NAME avic_bacnet_mstp_worker_fails_closed COMMAND avic-bacnet-mstp-c-worker)
  set_tests_properties(avic_bacnet_mstp_worker_fails_closed PROPERTIES WILL_FAIL TRUE)
endif()

option(AVIC_ENABLE_SANITIZERS "Enable AddressSanitizer and UndefinedBehaviorSanitizer" OFF)
if(AVIC_ENABLE_SANITIZERS)
  if(CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    foreach(target bacnet-stack avic_bacnet_mstp_config avic_bacnet_mstp_serial_hal avic_bacnet_mstp_dlmstp_port avic-bacnet-mstp-c-worker)
      target_compile_options(${target} PRIVATE -fsanitize=address,undefined -fno-omit-frame-pointer)
      target_link_options(${target} PRIVATE -fsanitize=address,undefined)
    endforeach()
    if(TARGET avic_bacnet_mstp_serial_hal_tests)
      target_compile_options(avic_bacnet_mstp_serial_hal_tests PRIVATE -fsanitize=address,undefined -fno-omit-frame-pointer)
      target_link_options(avic_bacnet_mstp_serial_hal_tests PRIVATE -fsanitize=address,undefined)
    endif()
    if(TARGET avic_bacnet_mstp_dlmstp_port_tests)
      target_compile_options(avic_bacnet_mstp_dlmstp_port_tests PRIVATE -fsanitize=address,undefined -fno-omit-frame-pointer)
      target_link_options(avic_bacnet_mstp_dlmstp_port_tests PRIVATE -fsanitize=address,undefined)
    endif()
    if(TARGET avic_bacnet_mstp_config_tests)
      target_compile_options(avic_bacnet_mstp_config_tests PRIVATE -fsanitize=address,undefined -fno-omit-frame-pointer)
      target_link_options(avic_bacnet_mstp_config_tests PRIVATE -fsanitize=address,undefined)
    endif()
  else()
    message(FATAL_ERROR "AVIC_ENABLE_SANITIZERS requires GCC or Clang")
  endif()
endif()

install(TARGETS avic-bacnet-mstp-c-worker RUNTIME DESTINATION bin)
