cmake_minimum_required(VERSION 3.20)
project(avic_bacnet_mstp_c_worker VERSION 0.1.0 LANGUAGES C)

include(CTest)
set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)

# Keep MS/TP as a distinct BACnet datalink build. Never enable BACDL_BIP here.
include(FetchContent)
set(BACNET_STACK_BUILD_APPS OFF CACHE BOOL "Disable upstream demo applications" FORCE)
set(BAC_ROUTING OFF CACHE BOOL "Disable BACnet routing in the MS/TP worker" FORCE)
set(BACDL_BIP OFF CACHE BOOL "Disable BACnet/IP in the MS/TP worker" FORCE)
set(BACDL_BIP6 OFF CACHE BOOL "Disable BACnet/IPv6 in the MS/TP worker" FORCE)
set(BACDL_MSTP ON CACHE BOOL "Enable BACnet MS/TP datalink" FORCE)
set(BACDL_BSC OFF CACHE BOOL "Disable BACnet/SC in the MS/TP worker" FORCE)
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

find_package(PkgConfig QUIET)
if(PkgConfig_FOUND)
  pkg_check_modules(JANSSON QUIET IMPORTED_TARGET jansson)
endif()
if(TARGET PkgConfig::JANSSON)
  set(AVIC_JANSSON_TARGET PkgConfig::JANSSON)
else()
  find_path(JANSSON_INCLUDE_DIR jansson.h REQUIRED)
  find_library(JANSSON_LIBRARY NAMES jansson REQUIRED)
  add_library(avic_jansson_external UNKNOWN IMPORTED)
  set_target_properties(avic_jansson_external PROPERTIES
    IMPORTED_LOCATION "${JANSSON_LIBRARY}"
    INTERFACE_INCLUDE_DIRECTORIES "${JANSSON_INCLUDE_DIR}")
  set(AVIC_JANSSON_TARGET avic_jansson_external)
endif()
if(UNIX AND NOT APPLE AND TARGET bacnet-stack)
  # Upstream Linux MS/TP ports use POSIX.1-2008 and glibc misc APIs.
  target_compile_definitions(bacnet-stack PRIVATE _DEFAULT_SOURCE)
endif()

add_library(avic_bacnet_mstp_config STATIC src/mstp_config.c)
target_include_directories(avic_bacnet_mstp_config PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/src)

add_executable(avic-bacnet-mstp-c-worker src/main.c)
if(WIN32)
  set(AVIC_MSTP_PLATFORM_LIBRARIES Rpcrt4)
else()
  find_library(AVIC_UUID_LIBRARY NAMES uuid REQUIRED)
  set(AVIC_MSTP_PLATFORM_LIBRARIES ${AVIC_UUID_LIBRARY})
endif()
target_link_libraries(avic-bacnet-mstp-c-worker PRIVATE
  avic_bacnet_mstp_config bacnet-stack ${AVIC_JANSSON_TARGET}
  ${AVIC_MSTP_PLATFORM_LIBRARIES})
set_property(TARGET avic-bacnet-mstp-c-worker PROPERTY C_STANDARD 11)

if(MSVC)
  target_compile_options(avic_bacnet_mstp_config PRIVATE /W4 /WX)
  target_compile_options(avic-bacnet-mstp-c-worker PRIVATE /W4 /WX)
else()
  target_compile_options(avic_bacnet_mstp_config PRIVATE -Wall -Wextra -Wpedantic -Werror)
  target_compile_options(avic-bacnet-mstp-c-worker PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()

if(BUILD_TESTING)
  add_executable(avic_bacnet_mstp_config_tests tests/test_mstp_config.c)
  target_link_libraries(avic_bacnet_mstp_config_tests PRIVATE avic_bacnet_mstp_config)
  if(MSVC)
    target_compile_options(avic_bacnet_mstp_config_tests PRIVATE /W4 /WX)
  else()
    target_compile_options(avic_bacnet_mstp_config_tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
  endif()
  add_test(NAME avic_bacnet_mstp_config_tests COMMAND avic_bacnet_mstp_config_tests)
endif()

option(AVIC_ENABLE_SANITIZERS "Enable AddressSanitizer and UndefinedBehaviorSanitizer" OFF)
if(AVIC_ENABLE_SANITIZERS)
  if(CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(avic_bacnet_mstp_config PRIVATE -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_compile_options(avic-bacnet-mstp-c-worker PRIVATE -fsanitize=address,undefined -fno-omit-frame-pointer)
    target_link_options(avic-bacnet-mstp-c-worker PRIVATE -fsanitize=address,undefined)
    if(TARGET avic_bacnet_mstp_config_tests)
      target_compile_options(avic_bacnet_mstp_config_tests PRIVATE -fsanitize=address,undefined -fno-omit-frame-pointer)
      target_link_options(avic_bacnet_mstp_config_tests PRIVATE -fsanitize=address,undefined)
    endif()
  else()
    message(FATAL_ERROR "AVIC_ENABLE_SANITIZERS requires GCC or Clang")
  endif()
endif()
