#!/usr/bin/env bash
# Build aio-app for Windows (x86_64-pc-windows-msvc) inside WSL via cargo-xwin
# and launch an isolated DEV instance (aio-dev.exe) on the Windows desktop.
#
# Usage:
#   ./scripts/dev-win.sh              # Incremental Debug build + launch DEV window
#   ./scripts/dev-win.sh --release    # Release build + launch with AIO_PROFILE=dev
#   ./scripts/dev-win.sh --no-build   # Re-copy & relaunch last built binary
#   ./scripts/dev-win.sh --stop       # Stop running aio-dev.exe only

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="x86_64-pc-windows-msvc"
PROFILE="debug"
DO_BUILD=1
STOP_ONLY=0

for arg in "$@"; do
  case "$arg" in
    --release)
      PROFILE="release"
      ;;
    --no-build)
      DO_BUILD=0
      ;;
    --stop)
      STOP_ONLY=1
      ;;
    -h|--help)
      sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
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
  (cd /mnt/c && "$WIN_PS" -NoProfile -NonInteractive -InputFormat None -Command "$1" </dev/null)
}

stop_dev_instance() {
  # Only stop aio-dev.exe so any installed production aio.exe is never touched.
  run_ps '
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

  AIO_HLSL_PATH="$win_hlsl" AIO_SHADER_OUT="$win_out" WSLENV="AIO_HLSL_PATH:AIO_SHADER_OUT" run_ps '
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

  BUILD_ARGS=(-p aio-app --target "$TARGET")
  if [[ "$PROFILE" == "release" ]]; then
    BUILD_ARGS+=(--release)
  fi

  START_TS=$(date +%s)
  echo "==> Building aio-app ($PROFILE, $TARGET)..."
  (cd "$ROOT_DIR" && cargo xwin build "${BUILD_ARGS[@]}")
  END_TS=$(date +%s)
  echo "==> Build finished in $((END_TS - START_TS))s."
fi

SRC_EXE="$ROOT_DIR/target/$TARGET/$PROFILE/aio.exe"
if [[ ! -f "$SRC_EXE" ]]; then
  echo "Error: built binary not found at $SRC_EXE" >&2
  exit 1
fi

WIN_LOCALAPPDATA="$(run_ps '[Console]::Write($env:LOCALAPPDATA)' | tr -d '\r')"
if [[ -z "$WIN_LOCALAPPDATA" ]]; then
  echo "Error: failed to resolve Windows %LOCALAPPDATA%." >&2
  exit 1
fi

DEV_DIR_WSL="$(wslpath -u "$WIN_LOCALAPPDATA")/all-in-one-dev"
DEV_BIN_DIR_WSL="$DEV_DIR_WSL/bin"
DEV_EXE_WSL="$DEV_BIN_DIR_WSL/aio-dev.exe"

mkdir -p "$DEV_BIN_DIR_WSL"
stop_dev_instance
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

sleep 3
run_ps '
  $dir = Join-Path $env:LOCALAPPDATA "all-in-one-dev"
  $err = Join-Path $dir "dev-stderr.log"
  $p = Get-Process -Name "aio-dev" -ErrorAction SilentlyContinue | Select-Object -First 1
  if (-not $p) {
    Write-Error "aio-dev.exe is not running after startup."
    Get-Content $err -ErrorAction SilentlyContinue | Select-Object -Last 20
    exit 1
  }
  Write-Host "==> All-in-One · DEV is running (PID=$($p.Id), profile=all-in-one-dev, title=$($p.MainWindowTitle))."
'
