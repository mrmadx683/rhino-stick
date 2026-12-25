@echo off
setlocal
pushd "%~dp0.." || exit /b 1
set "RUSTFLAGS=-C target-feature=+crt-static"
set "CARGO_TARGET_DIR=%CD%\target\standalone"
cargo build --locked --release --target x86_64-pc-windows-msvc -p rhino-gui --no-default-features --features standalone
if errorlevel 1 goto fail
copy /y "%CARGO_TARGET_DIR%\x86_64-pc-windows-msvc\release\rhino-gui.exe" "%CARGO_TARGET_DIR%\Rhino-X55.exe" >nul
if errorlevel 1 goto fail
echo Built "%CARGO_TARGET_DIR%\Rhino-X55.exe"
popd
exit /b 0
:fail
popd
exit /b 1
