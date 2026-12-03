cmake_minimum_required(VERSION 3.20)
project(avic_modbus_c_workers VERSION 0.2.0 LANGUAGES C)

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
  add_executable(${target_name} src/main.c src/modbus_rtu_handle.c)
  target_compile_definitions(${target_name} PRIVATE ${transport_definition}=1)
  target_link_libraries(${target_name} PRIVATE ${LIBMODBUS_TARGET} ${JANSSON_TARGET})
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
