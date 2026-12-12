# SPDX-License-Identifier: ISC
cmake_minimum_required(VERSION 3.21)
project(stream_sdk_components LANGUAGES C CXX)
find_package(Wirelink CONFIG REQUIRED OPTIONAL_COMPONENTS cpp_usb_ctrl
  PATHS "${WLC_TEST_WIRELINK_PREFIX}" NO_DEFAULT_PATH)
if(TARGET Wirelink::cpp_usb_ctrl)
  file(TOUCH "${CMAKE_CURRENT_BINARY_DIR}/usb_ctrl")
endif()
