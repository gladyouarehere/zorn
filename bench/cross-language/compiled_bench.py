"""Build and measure optional .NET, SBCL and OCaml AWFY adapters."""
import os
from pathlib import Path
import shutil
import subprocess

import dynamic_bench

HERE = Path(__file__).resolve().parent
SPECS = (
    dynamic_bench.RuntimeSpec(".NET (CoreCLR)", "dotnet", "dotnet", ("DOTNET_TieredCompilation=1", "COMPlus_TieredCompilation=1"), True, "", ""),
    dynamic_bench.RuntimeSpec(".NET (NativeAOT)", "dotnet", "dotnet", (), False, "", ""),
    dynamic_bench.RuntimeSpec("SBCL", "sbcl", "sbcl", (), False, "", ""),
    dynamic_bench.RuntimeSpec("OCaml", "ocamlopt", "ocamlopt", (), False, "", ""),
)
BY_LABEL = {spec.label: spec for spec in SPECS}
ENGINES = {"dotnet": "dotnet", "sbcl": "SBCL", "ocamlopt": "OCaml"}


def discover_tools():
    return {name: shutil.which(name) for name in ("dotnet", "sbcl", "ocamlopt")}


def labels(tools):
    return [spec.label for spec in SPECS if tools.get(spec.key)]


def missing_labels(tools):
    return [spec.label for spec in SPECS if not tools.get(spec.key)]


def _build(command, *, cwd=None, env=None):
    try:
        return subprocess.check_output(command, cwd=cwd, env=env, stderr=subprocess.STDOUT, text=True).strip()
    except subprocess.CalledProcessError as error:
        raise RuntimeError(f"benchmark build failed: {error.cmd}\n{error.output}") from error


def build(out, tools):
    artifacts, metadata = {}, {}

    def record(label, command, files, version, flags):
        sizes = {path.name: path.stat().st_size for path in files}
        artifacts[label] = command
        metadata[label] = {"version": version, "build_flags": flags,
                           "binary_bytes": sum(sizes.values()), "binary_files": sizes}

    if tools.get("dotnet"):
        dotnet = tools["dotnet"]
        version = _build([dotnet, "--version"])
        project = HERE / "dotnet/CrossLanguage.csproj"
        for label, directory, flags in (
            (".NET (CoreCLR)", "dotnet-jit", []),
            (".NET (NativeAOT)", "dotnet-aot", ["-r", "linux-x64", "--self-contained", "-p:PublishAot=true"]),
        ):
            target = out / directory
            options = ["-c", "Release", "-o", str(target),
                       f"-p:BaseIntermediateOutputPath={out / (directory + '-obj')}/",
                       f"-p:BaseOutputPath={out / (directory + '-bin')}/", *flags]
            _build([dotnet, "publish", str(project), *options])
            executable = target / "CrossLanguage"
            files = [executable] if flags else [target / name for name in (
                "CrossLanguage", "CrossLanguage.dll", "CrossLanguage.deps.json", "CrossLanguage.runtimeconfig.json")]
            command = [executable]
            if not flags:
                command = ["env", *BY_LABEL[label].flags, executable]
            record(label, command, files, version, options)

    if tools.get("sbcl"):
        sbcl = tools["sbcl"]
        version = _build([sbcl, "--version"])
        executable = out / "awfy-sbcl"
        env = {**os.environ, "ZORN_AWFY_SOURCE": str(HERE / "CrossLanguageSbcl.lisp"),
               "ZORN_AWFY_OUTPUT": str(executable)}
        flags = ["--noinform", "--disable-debugger",
                 "--eval", '(compile-file (sb-ext:posix-getenv "ZORN_AWFY_SOURCE") :output-file (concatenate (quote string) (sb-ext:posix-getenv "ZORN_AWFY_OUTPUT") ".fasl"))',
                 "--eval", '(load (concatenate (quote string) (sb-ext:posix-getenv "ZORN_AWFY_OUTPUT") ".fasl"))',
                 "--eval", '(sb-ext:save-lisp-and-die (sb-ext:posix-getenv "ZORN_AWFY_OUTPUT") :toplevel (function main) :executable t)']
        _build([sbcl, *flags], env=env)
        record("SBCL", [executable], [executable], version, flags)

    if tools.get("ocamlopt"):
        ocaml = tools["ocamlopt"]
        version = _build([ocaml, "-version"])
        source = out / "ocaml-source"
        source.mkdir()
        for name in ("CrossLanguageOcaml.ml", "CrossLanguageOcamlClock.c"):
            shutil.copyfile(HERE / name, source / name)
        executable = out / "awfy-ocaml"
        flags = ["-O3", "-o", str(executable), "CrossLanguageOcamlClock.c", "CrossLanguageOcaml.ml"]
        _build([ocaml, *flags], cwd=source)
        record("OCaml", [executable], [executable], version, flags)
    return artifacts, metadata


def commands(out, artifacts, name, case, sweep_mode, base_work, warmup_override, samples_override):
    commands, budgets = {}, {}
    for label, executable in artifacts.items():
        spec = BY_LABEL[label]
        warmup, samples = dynamic_bench.iterations(
            spec, name, sweep_mode, base_work, case.work_units, warmup_override, samples_override,
        )
        variant = "matched" if sweep_mode else "upstream"
        commands[label] = [out / "storage_rss", *executable, name, variant, str(case.size),
                           str(case.expected), str(warmup), str(samples)]
        budgets[label] = (warmup, samples)
    return commands, budgets


def sample(command, label):
    result = dynamic_bench.sample(command, label, ready_line=True)
    spec = BY_LABEL[label]
    runtime = result["runtime"]
    if runtime.get("engine") != ENGINES[spec.key] or runtime.get("jit_enabled") is not spec.jit:
        raise ValueError(f"{label}: unexpected runtime metadata {runtime}")
    return result


def summarize(runs, label, command, build_info, budget, stats):
    summary = dynamic_bench.summarize(runs, BY_LABEL[label], command, build_info["version"], budget, stats)
    summary["binary_bytes"] = build_info["binary_bytes"]
    summary["binary_files"] = build_info["binary_files"]
    summary["cold_startup_ns"] = stats([run["cold_startup_ns"] for run in runs])
    return summary
