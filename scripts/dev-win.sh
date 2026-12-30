#!/usr/bin/env bash
# Build aio-app for Windows (x86_64-pc-windows-msvc) inside WSL via cargo-xwin
# and launch an isolated DEV instance (aio-dev.exe) on the Windows desktop.
#
# Usage:
#   ./scripts/dev-win.sh              # Incremental Debug build + launch DEV window
#   ./scripts/dev-win.sh --release    # Release build + launch with AIO_PROFILE=dev
#   ./scripts/dev-win.sh --build-only # Build Windows binary with D3D11 shaders only
#   ./scripts/dev-win.sh --no-build   # Re-copy & relaunch last built binary
#   ./scripts/dev-win.sh --status     # Check running aio-dev.exe process & recent logs
#   ./scripts/dev-win.sh --logs       # Print recent dev-stdout.log / dev-stderr.log
#   ./scripts/dev-win.sh --stop       # Stop running aio-dev.exe only

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="x86_64-pc-windows-msvc"
PROFILE="debug"
DO_BUILD=1
BUILD_ONLY=0
STOP_ONLY=0
STATUS_ONLY=0
LOGS_ONLY=0

for arg in "$@"; do
  case "$arg" in
    --release)
      PROFILE="release"
      ;;
    --build-only)
      BUILD_ONLY=1
      ;;
    --no-build)
      DO_BUILD=0
      ;;
    --status)
      STATUS_ONLY=1
      ;;
    --logs)
      LOGS_ONLY=1
      ;;
    --stop)
      STOP_ONLY=1
      ;;
    -h|--help)
      sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

WIN_PS="/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe"
if [[ ! -x "$WIN_PS" ]]; then
  echo "Error: Windows interop ($WIN_PS) not available. Run this script inside WSL." >&2
  exit 1
fi

run_ps() {
  local timeout_secs="${AIO_PS_TIMEOUT:-30}"
  if command -v timeout >/dev/null 2>&1; then
    (cd /mnt/c && timeout --kill-after=5s "${timeout_secs}s" "$WIN_PS" -NoProfile -NonInteractive -InputFormat None -Command "$1" </dev/null)
  else
    (cd /mnt/c && "$WIN_PS" -NoProfile -NonInteractive -InputFormat None -Command "$1" </dev/null)
  fi
}

resolve_dev_dir_wsl() {
  local win_localappdata
  win_localappdata="$(AIO_PS_TIMEOUT=15 run_ps '[Console]::Write($env:LOCALAPPDATA)' | tr -d '\r')"
  if [[ -z "$win_localappdata" ]]; then
    echo "Error: failed to resolve Windows %LOCALAPPDATA%." >&2
    return 1
  fi
  printf '%s/all-in-one-dev\n' "$(wslpath -u "$win_localappdata")"
}

print_dev_logs() {
  local dev_dir="$1"
  local lines="${2:-30}"
  local out_log="$dev_dir/dev-stdout.log"
  local err_log="$dev_dir/dev-stderr.log"
  echo "--- dev-stderr.log ---"
  if [[ -s "$err_log" ]]; then
    tail -n "$lines" "$err_log"
  else
    echo "(empty)"
  fi
  echo "--- dev-stdout.log ---"
  if [[ -s "$out_log" ]]; then
    tail -n "$lines" "$out_log"
  else
    echo "(empty)"
  fi
}

stop_dev_instance() {
  # Only stop aio-dev.exe so any installed production aio.exe is never touched.
  AIO_PS_TIMEOUT=20 run_ps '
    $procs = Get-Process -Name "aio-dev" -ErrorAction SilentlyContinue
    if ($procs) {
      $procs | Stop-Process -Force -ErrorAction SilentlyContinue
      for ($i = 0; $i -lt 20; $i++) {
        if (-not (Get-Process -Name "aio-dev" -ErrorAction SilentlyContinue)) { break }
        Start-Sleep -Milliseconds 150
      }
    }
    exit 0
  ' >/dev/null || true
}

if [[ "$STOP_ONLY" -eq 1 ]]; then
  stop_dev_instance
  echo "Stopped aio-dev.exe."
  exit 0
fi

if [[ "$LOGS_ONLY" -eq 1 ]]; then
  DEV_DIR_WSL="$(resolve_dev_dir_wsl)"
  print_dev_logs "$DEV_DIR_WSL" 60
  exit 0
fi

if [[ "$STATUS_ONLY" -eq 1 ]]; then
  DEV_DIR_WSL="$(resolve_dev_dir_wsl)"
  AIO_PS_TIMEOUT=15 run_ps '
    $procs = @(Get-Process -Name "aio-dev" -ErrorAction SilentlyContinue)
    if ($procs.Count -eq 0) {
      Write-Host "==> All-in-One · DEV is NOT running."
      exit 3
    }
    foreach ($p in $procs) {
      $memMb = [Math]::Round($p.WorkingSet64 / 1MB, 1)
      Write-Host "==> All-in-One · DEV is running (PID=$($p.Id), mem=${memMb}MB, title=$($p.MainWindowTitle))."
    }
  ' || rc=$?
  print_dev_logs "$DEV_DIR_WSL" 15
  exit "${rc:-0}"
fi

# Compile gpui_renderer_d3d11 HLSL shaders once using Windows' built-in D3DCompiler_47.dll.
# Recompiles automatically only if shaders.hlsl changes (e.g., after a GPUI upgrade).
ensure_gpui_shaders() {
  local cargo_home="${CARGO_HOME:-$HOME/.cargo}"
  local hlsl_path=""
  hlsl_path="$(find "$cargo_home/registry/src" -path "*gpui_renderer_d3d11*/src/shaders.hlsl" 2>/dev/null | sort -V | tail -n 1 || true)"
  if [[ -z "$hlsl_path" || ! -f "$hlsl_path" ]]; then
    echo "Error: gpui_renderer_d3d11 shaders.hlsl not found under $cargo_home/registry/src" >&2
    exit 1
  fi

  local out_dir="$ROOT_DIR/target/$TARGET/gpui-shaders"
  local stamp_file="$out_dir/.shaders.sha256"
  local cur_hash
  cur_hash="$(sha256sum "$hlsl_path" | awk '{print $1}')"

  if [[ -f "$stamp_file" && "$(cat "$stamp_file")" == "$cur_hash" && -f "$out_dir/quad_ps.cso" ]]; then
    export GPUI_SHADERS_DIR="$out_dir"
    return 0
  fi

  echo "==> Precompiling GPUI D3D11 HLSL shaders via Windows D3DCompiler_47.dll..."
  mkdir -p "$out_dir"
  local win_hlsl win_out
  win_hlsl="$(wslpath -w "$hlsl_path")"
  win_out="$(wslpath -w "$out_dir")"

  AIO_PS_TIMEOUT=60 AIO_HLSL_PATH="$win_hlsl" AIO_SHADER_OUT="$win_out" WSLENV="AIO_HLSL_PATH:AIO_SHADER_OUT" run_ps '
    Add-Type @"
    using System;
    using System.IO;
    using System.Runtime.InteropServices;
    public class HlslCompiler {
      [DllImport("D3DCompiler_47.dll", CallingConvention = CallingConvention.StdCall, CharSet = CharSet.Ansi)]
      private static extern int D3DCompile(
        byte[] pSrcData, UIntPtr SrcDataSize, string pSourceName,
        IntPtr pDefines, IntPtr pInclude, string pEntrypoint, string pTarget,
        uint Flags1, uint Flags2, out IntPtr ppCode, out IntPtr ppErrorMsgs);

      [UnmanagedFunctionPointer(CallingConvention.StdCall)] private delegate IntPtr GetPtrDel(IntPtr self);
      [UnmanagedFunctionPointer(CallingConvention.StdCall)] private delegate UIntPtr GetSizeDel(IntPtr self);
      [UnmanagedFunctionPointer(CallingConvention.StdCall)] private delegate uint ReleaseDel(IntPtr self);

      private static byte[] ReadBlob(IntPtr blob) {
        IntPtr vtbl = Marshal.ReadIntPtr(blob);
        var getPtr = Marshal.GetDelegateForFunctionPointer<GetPtrDel>(Marshal.ReadIntPtr(vtbl, 3 * IntPtr.Size));
        var getSize = Marshal.GetDelegateForFunctionPointer<GetSizeDel>(Marshal.ReadIntPtr(vtbl, 4 * IntPtr.Size));
        IntPtr ptr = getPtr(blob);
        int size = (int)getSize(blob).ToUInt64();
        byte[] data = new byte[size];
        Marshal.Copy(ptr, data, 0, size);
        return data;
      }

      private static void ReleaseBlob(IntPtr blob) {
        if (blob == IntPtr.Zero) return;
        IntPtr vtbl = Marshal.ReadIntPtr(blob);
        var rel = Marshal.GetDelegateForFunctionPointer<ReleaseDel>(Marshal.ReadIntPtr(vtbl, 2 * IntPtr.Size));
        rel(blob);
      }

      public static void CompileAll(string hlslPath, string outDir) {
        byte[] src = File.ReadAllBytes(hlslPath);
        string[] modules = {
          "quad", "opaque_quad", "shadow", "path_tile",
          "underline", "monochrome_sprite", "subpixel_sprite", "polychrome_sprite"
        };
        string[,] stages = { { "vertex", "vs" }, { "fragment", "ps" } };
        uint flags1 = 0x8000; // D3DCOMPILE_OPTIMIZATION_LEVEL3 (/O3)
        for (int i = 0; i < modules.Length; i++) {
          for (int j = 0; j < 2; j++) {
            string entry = modules[i] + "_" + stages[j, 0];
            string target = stages[j, 1] + "_4_1";
            IntPtr code = IntPtr.Zero, errs = IntPtr.Zero;
            int hr = D3DCompile(src, (UIntPtr)src.Length, "shaders.hlsl", IntPtr.Zero, IntPtr.Zero, entry, target, flags1, 0, out code, out errs);
            if (hr != 0) {
              string msg = errs != IntPtr.Zero ? System.Text.Encoding.UTF8.GetString(ReadBlob(errs)) : ("HRESULT 0x" + hr.ToString("X"));
              ReleaseBlob(errs);
              ReleaseBlob(code);
              throw new Exception("Failed compiling " + entry + ": " + msg);
            }
            byte[] bytecode = ReadBlob(code);
            ReleaseBlob(code);
            ReleaseBlob(errs);
            File.WriteAllBytes(Path.Combine(outDir, modules[i] + "_" + stages[j, 1] + ".cso"), bytecode);
          }
        }
      }
    }
"@
    [HlslCompiler]::CompileAll($env:AIO_HLSL_PATH, $env:AIO_SHADER_OUT)
  '

  printf '%s\n' "$cur_hash" > "$stamp_file"
  export GPUI_SHADERS_DIR="$out_dir"
}

# Ensure cargo and LLVM (clang-cl / lld-link / llvm-lib / llvm-rc) are on PATH.
[[ -d "$HOME/.cargo/bin" ]] && export PATH="$HOME/.cargo/bin:$PATH"
if [[ -n "${XWIN_LLVM_BIN:-}" && -d "$XWIN_LLVM_BIN" ]]; then
  export PATH="$XWIN_LLVM_BIN:$PATH"
elif ! command -v clang-cl >/dev/null 2>&1 && [[ -d "$HOME/miniforge3/envs/xwin-llvm/bin" ]]; then
  export PATH="$HOME/miniforge3/envs/xwin-llvm/bin:$PATH"
fi

if [[ "$DO_BUILD" -eq 1 ]]; then
  if ! command -v cargo-xwin >/dev/null 2>&1; then
    echo "Error: cargo-xwin not found in PATH." >&2
    exit 1
  fi
  if ! command -v clang-cl >/dev/null 2>&1; then
    echo "Error: clang-cl not found in PATH. Set XWIN_LLVM_BIN to your LLVM bin directory." >&2
    exit 1
  fi

  ensure_gpui_shaders

  BUILD_ARGS=(--locked -p aio-app --target "$TARGET")
  if [[ "$PROFILE" == "release" ]]; then
    BUILD_ARGS+=(--release)
  fi

  START_TS=$(date +%s)
  echo "==> Building aio-app ($PROFILE, $TARGET, GPUI_SHADERS_DIR=$GPUI_SHADERS_DIR)..."
  (cd "$ROOT_DIR" && cargo xwin build "${BUILD_ARGS[@]}")
  END_TS=$(date +%s)
  echo "==> Build finished in $((END_TS - START_TS))s."
fi

if [[ "$BUILD_ONLY" -eq 1 ]]; then
  exit 0
fi

SRC_EXE="$ROOT_DIR/target/$TARGET/$PROFILE/aio.exe"
if [[ ! -f "$SRC_EXE" ]]; then
  echo "Error: built binary not found at $SRC_EXE" >&2
  exit 1
fi

DEV_DIR_WSL="$(resolve_dev_dir_wsl)"
DEV_BIN_DIR_WSL="$DEV_DIR_WSL/bin"
DEV_EXE_WSL="$DEV_BIN_DIR_WSL/aio-dev.exe"

mkdir -p "$DEV_BIN_DIR_WSL"
stop_dev_instance
# Clear stale logs before launch so startup verification only inspects the fresh run.
: > "$DEV_DIR_WSL/dev-stdout.log"
: > "$DEV_DIR_WSL/dev-stderr.log"
cp -f "$SRC_EXE" "$DEV_EXE_WSL"

echo "==> Launching All-in-One · DEV on Windows..."
# Detach via setsid with stdin/stdout/stderr closed so WSL interop never blocks
# waiting on the launched Windows GUI process.
# Always pin AIO_PROFILE=dev so even --release dev builds stay isolated from production data.
setsid bash -c '
  cd /mnt/c && exec "$1" -NoProfile -NonInteractive -InputFormat None -Command "
    \$dir = Join-Path \$env:LOCALAPPDATA \"all-in-one-dev\"
    \$exe = Join-Path \$dir \"bin\\aio-dev.exe\"
    \$out = Join-Path \$dir \"dev-stdout.log\"
    \$err = Join-Path \$dir \"dev-stderr.log\"
    \$env:AIO_PROFILE = \"dev\"
    Start-Process -FilePath \$exe -WorkingDirectory (Split-Path \$exe) -RedirectStandardOutput \$out -RedirectStandardError \$err
  "
' _ "$WIN_PS" </dev/null >/dev/null 2>&1 &

AIO_PS_TIMEOUT=25 run_ps '
  $dir = Join-Path $env:LOCALAPPDATA "all-in-one-dev"
  $err = Join-Path $dir "dev-stderr.log"
  $out = Join-Path $dir "dev-stdout.log"
  $p = $null
  $windowReady = $false
  $startupError = $null
  for ($i = 0; $i -lt 48; $i++) {
    if (Test-Path $err) {
      $errText = Get-Content $err -Raw -ErrorAction SilentlyContinue
      if ($errText -and $errText -match "failed to open GPUI window|panicked at") {
        $startupError = $errText.Trim()
        break
      }
    }
    $p = Get-Process -Name "aio-dev" -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($p) {
      $outText = if (Test-Path $out) { Get-Content $out -Raw -ErrorAction SilentlyContinue } else { "" }
      if ($p.MainWindowTitle -or ($outText -and $outText -match "GPUI window opened successfully")) {
        $windowReady = $true
        break
      }
    }
    Start-Sleep -Milliseconds 250
  }
  if ($startupError) {
    Get-Process -Name "aio-dev" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Write-Error "aio-dev.exe failed to open window (killed zombie process):`n$startupError"
    if (Test-Path $out) { Get-Content $out -Tail 20 }
    exit 1
  }
  if (-not $p) {
    Write-Error "aio-dev.exe is not running after startup (waited 12s)."
    if (Test-Path $err) { Get-Content $err -Tail 20 }
    if (Test-Path $out) { Get-Content $out -Tail 20 }
    exit 1
  }
  if (-not $windowReady) {
    Write-Error "aio-dev.exe (PID=$($p.Id)) started but GPUI window did not open within 12s."
    if (Test-Path $err) { Get-Content $err -Tail 20 }
    if (Test-Path $out) { Get-Content $out -Tail 20 }
    exit 1
  }
  $memMb = [Math]::Round($p.WorkingSet64 / 1MB, 1)
  Write-Host "==> All-in-One · DEV is running (PID=$($p.Id), mem=${memMb}MB, profile=all-in-one-dev, title=$($p.MainWindowTitle))."
'
