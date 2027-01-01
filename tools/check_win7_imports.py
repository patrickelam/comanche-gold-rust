#!/usr/bin/env python3
"""Structural Windows 7 import-table gate for the release artifact.

The x86_64-win7-windows-msvc target only fixes the standard library's
compatibility behavior; dependencies can still import newer operating-system
APIs directly, and a single static import from a module missing on Windows 7
(combase.dll was the shipped instance) stops the binary from loading at all.
This checker parses `llvm-readobj --coff-imports` output and enforces:

1. Regular imports (resolved by the OS loader at process start) may only
   come from modules that ship in-box with Windows 7. This is an allowlist,
   so any future module - combase, api-ms-win-*, bcryptprimitives, ucrtbase,
   vcruntime, WinRT DLLs, anything - fails the release build rather than
   reaching users.
2. Delay-import modules are restricted to the approved set. combase.dll is
   approved because cg-shell's `__pfnDliFailureHook2` substitutes ole32.dll
   when the load fails, and ole32 exports the same COM task-memory allocator
   functions on Windows 7; combase symbols are therefore limited to that
   ole32-resolvable subset. d3dcompiler_47.dll is approved because wgpu's
   DX12 backend is unreachable on Windows 7, so its D3DCompile import is
   dead code there.
3. Named post-Windows-7 functions are rejected anywhere in the dump,
   including delay tables: no redirect exists for them because they exist
   in no Windows 7 DLL at all.
4. Unrecognized dump structure fails conservatively.

Usage: python tools/check_win7_imports.py <dump-file>   ('-' for stdin)
"""

from __future__ import annotations

import re
import sys

# Modules present on a stock Windows 7 installation. Lowercase.
REGULAR_MODULE_ALLOWLIST = {
    "advapi32.dll",
    "dinput8.dll",
    "dwmapi.dll",
    "gdi32.dll",
    "imm32.dll",
    "kernel32.dll",
    "ntdll.dll",
    "ole32.dll",
    "oleaut32.dll",
    "opengl32.dll",
    "setupapi.dll",
    "shell32.dll",
    "user32.dll",
    "uxtheme.dll",
    "ws2_32.dll",
}

APPROVED_DELAY_MODULES = {"combase.dll", "d3dcompiler_47.dll"}

# combase.dll delay-imports resolve through the ole32.dll substitution in
# cg-shell's delay-load failure hook, so they are limited to symbols ole32
# exports on Windows 7. Lowercase.
OLE32_WIN7_EXPORTS = {
    "cocreatefreethreadedmarshaler",
    "cotaskmemalloc",
    "cotaskmemfree",
    "cotaskmemrealloc",
}

# Post-Windows-7 APIs that must not appear in the artifact at all: they
# exist in no Windows 7 DLL, so neither delay-loading nor module redirection
# can save a binary that references them.
FORBIDDEN_FUNCTIONS = {
    "CoDecrementMTAUsage",
    "CoIncrementMTAUsage",
    "CreateFile2",
    "EnableMouseInPointer",
    "GetDpiForSystem",
    "GetDpiForWindow",
    "GetPointerInfo",
    "GetPointerType",
    "GetSystemTimePreciseAsFileTime",
    "GetTempPath2W",
    "GetThreadDescription",
    "IsWow64Process2",
    "ProcessPrng",
    "RegisterPointerInputTarget",
    "RoActivateInstance",
    "RoGetActivationFactory",
    "RoInitialize",
    "RoOriginateError",
    "RoUninitialize",
    "SetThreadDescription",
    "UnregisterPointerInputTarget",
    "WaitOnAddress",
    "WakeByAddressAll",
    "WakeByAddressSingle",
}

SCOPE_OPEN = re.compile(r"^\s*(Import|DelayImport) \{\s*$")
SCOPE_CLOSE = re.compile(r"^\s*}\s*$")
NAME_LINE = re.compile(r"^\s*Name: (\S+)\s*$")
SYMBOL_LINE = re.compile(r"^\s*Symbol: (\S.*?) \(\d+\)\s*$")


def parse_coff_imports(text: str):
    """Parse readobj output into (regular, delay) module->symbols maps.

    Raises ValueError on structurally unrecognized input; the caller treats
    that as a gate failure because a silently misparsed dump is a bypass.
    """
    regular: dict[str, list[str]] = {}
    delay: dict[str, list[str]] = {}
    # Stack of open scopes: ("Import"|"DelayImport", name-or-None).
    stack: list[list] = []
    saw_import_scope = False

    for line in text.splitlines():
        open_match = SCOPE_OPEN.match(line)
        if open_match:
            stack.append([open_match.group(1), None])
            saw_import_scope = True
            continue
        if SCOPE_CLOSE.match(line):
            if not stack:
                raise ValueError("unbalanced closing brace")
            stack.pop()
            continue
        name_match = NAME_LINE.match(line)
        if name_match and stack:
            stack[-1][1] = name_match.group(1)
            continue
        symbol_match = SYMBOL_LINE.match(line)
        if symbol_match and stack:
            symbol = symbol_match.group(1).strip()
            # Attribute the symbol to the nearest enclosing scope that has a
            # DLL name: a nested Import inside DelayImport carries no name,
            # so its symbols belong to the DelayImport's module.
            owner = None
            for scope in reversed(stack):
                if scope[1] is not None:
                    owner = scope
                    break
            if owner is None:
                raise ValueError(f"symbol outside any named module: {symbol}")
            in_delay = any(scope[0] == "DelayImport" for scope in stack)
            table = delay if in_delay else regular
            table.setdefault(owner[1], []).append(symbol)
            continue

    if stack:
        raise ValueError("unclosed scope at end of dump")
    if not saw_import_scope:
        raise ValueError("no Import blocks found in dump")
    if not regular:
        raise ValueError("no regular imports found in dump")
    return regular, delay


def check(text: str) -> list[str]:
    failures: list[str] = []
    try:
        regular, delay = parse_coff_imports(text)
    except ValueError as error:
        return [f"unrecognized import dump structure: {error}"]

    for module in sorted(regular):
        if module.lower() not in REGULAR_MODULE_ALLOWLIST:
            failures.append(
                f"regular import module {module} is not an in-box Windows 7 library; "
                "the OS loader resolves it at process start, so the artifact will not run"
            )
    for module in sorted(delay):
        if module.lower() not in APPROVED_DELAY_MODULES:
            failures.append(
                f"delay-import module {module} is not in the approved set {sorted(APPROVED_DELAY_MODULES)}"
            )
    for module, symbols in sorted(delay.items()):
        if module.lower() != "combase.dll":
            continue
        for symbol in symbols:
            if symbol.lower() not in OLE32_WIN7_EXPORTS:
                failures.append(
                    f"combase.dll delay-import {symbol} is not exported by Windows 7 ole32.dll; "
                    "the failure-hook substitution cannot resolve it"
                )
    for table, label in ((regular, "regular"), (delay, "delay")):
        for module, symbols in sorted(table.items()):
            for symbol in symbols:
                if symbol in FORBIDDEN_FUNCTIONS:
                    failures.append(
                        f"{label} import {module}!{symbol} is a post-Windows-7 API"
                    )
    return failures


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    if sys.argv[1] == "-":
        text = sys.stdin.read()
    else:
        with open(sys.argv[1], encoding="utf-8") as handle:
            text = handle.read()
    failures = check(text)
    if failures:
        print("Windows 7 import compatibility check failed:", file=sys.stderr)
        for failure in failures:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("Windows 7 import compatibility check passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
