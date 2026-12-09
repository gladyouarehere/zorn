#!/bin/sh
# Installs or removes the Zorn toolchain in a prefix (DESIGN.md §10.6, "First program").
# `make install` and `make uninstall` call it; it can also be run directly from the repository
# root after `make install-build`:
#
#   sh packaging/linux/install.sh install   [PREFIX]   # default: $HOME/.local
#   sh packaging/linux/install.sh uninstall [PREFIX]
#
# Environment:
#   DESTDIR      staging root for packaging; files go to $DESTDIR$PREFIX
#   ZORN_CLI       the zorn executable to install  (default: compiler/target/release/zorn)
#   ZORN_RUNTIME   the runtime build directory holding zorn-host, its qualification record
#                zorn-host.profile and zorn-host.evidence.json (default: runtime/build)
#   SKILLS_DIR   opt-in: register the installed agent skill with an agent that loads SKILL.md
#                directories from this absolute directory, e.g. $HOME/.claude/skills for Claude
#                Code. Install adds one symbolic link SKILLS_DIR/zorn to
#                PREFIX/share/zorn/skill/zorn and refuses, before writing anything, if
#                SKILLS_DIR/zorn exists and is not that link. Not allowed with DESTDIR.
#
# Layout under PREFIX:
#   bin/zorn                                   the compiler and CLI
#   bin/zorn-host                              the production host (found next to zorn)
#   bin/zorn-host.profile                      its stack qualification (read as <exe>.profile)
#   share/zorn/zorn-host.evidence.json    the qualification evidence for that build
#   share/zorn/platform/base.zornplatform.json   the platform manifest the host implements
#   share/zorn/skill/zorn/SKILL.md        the agent skill for this CLI (skill/zorn)
#   share/zorn/stdlib/LIBRARY/...         the standard library sources (stdlib/), which a project
#                                         copies in (`zorn doc map` shows the command)
#   share/zorn/install-manifest                what this script installed (read by uninstall)
#
# The manifest lists every installed file with its SHA-256 and every directory the install
# created (`.` is the prefix itself), plus the skill link (`link skill PATH`) and the directories
# created for it (`linkdir skill PATH`) when SKILLS_DIR registered one. Uninstall removes a file
# only while it still has the installed content, then the directories it created if they are
# empty, then the manifest. It removes the skill link only while it still points at this
# prefix's skill. Files it did not install are never touched. Each file is written to a
# temporary name and renamed into place, so a running host or compiler keeps its executable.
set -eu

die() {
    echo "zorn install: $*" >&2
    exit 1
}

usage() {
    echo "usage: sh packaging/linux/install.sh install|uninstall [PREFIX]" >&2
    exit 2
}

[ $# -ge 1 ] && [ $# -le 2 ] || usage
action=$1
prefix=${2:-${HOME:?HOME is not set}/.local}
case $prefix in /*) ;; *) die "PREFIX must be an absolute path: $prefix" ;; esac
case ${DESTDIR:-} in '' | /*) ;; *) die "DESTDIR must be an absolute path: $DESTDIR" ;; esac
root=${DESTDIR:-}$prefix
manifest_rel=share/zorn/install-manifest
manifest=$root/$manifest_rel
# What a registered skill link points at: the installed skill directory, outside any DESTDIR.
skill_target=$prefix/share/zorn/skill/zorn

# ours LINK: LINK is a symbolic link to this prefix's installed skill.
ours() {
    [ -L "$1" ] && [ "$(readlink "$1")" = "$skill_target" ]
}

hash_of() {
    sha256sum "$1" | cut -d' ' -f1
}

do_uninstall() {
    if [ ! -f "$manifest" ]; then
        echo "zorn: nothing installed in $root"
        return 0
    fi
    kept=0
    dirs=
    linkdirs=
    while read -r kind a b; do
        case $kind in
            file)
                path=$root/$b
                if [ -f "$path" ] && [ ! -L "$path" ] && [ "$(hash_of "$path")" = "$a" ]; then
                    rm -f "$path"
                elif [ -e "$path" ] || [ -L "$path" ]; then
                    echo "zorn: kept $path: changed since it was installed" >&2
                    kept=$((kept + 1))
                fi
                ;;
            dir) dirs="$a $dirs" ;; # deepest last in the manifest, so removed first
            link)
                if ours "$b"; then
                    rm -f "$b"
                elif [ -e "$b" ] || [ -L "$b" ]; then
                    echo "zorn: kept $b: no longer the link to $skill_target" >&2
                    kept=$((kept + 1))
                fi
                ;;
            linkdir) linkdirs="$b
$linkdirs" ;;
            '' | '#'*) ;;
            *) die "unreadable manifest line in $manifest: $kind" ;;
        esac
    done <"$manifest"
    rm -f "$manifest"
    for d in $dirs; do
        if [ "$d" = . ]; then path=$root; else path=$root/$d; fi
        [ -d "$path" ] && rmdir "$path" 2>/dev/null || :
    done
    printf '%s' "$linkdirs" | while IFS= read -r d; do
        [ -n "$d" ] && [ -d "$d" ] && rmdir "$d" 2>/dev/null || :
    done
    if [ "$kept" -gt 0 ]; then
        echo "zorn: uninstalled from $root; kept $kept changed file(s)"
    else
        echo "zorn: uninstalled from $root"
    fi
}

do_install() {
    cli=${ZORN_CLI:-compiler/target/release/zorn}
    rt=${ZORN_RUNTIME:-runtime/build}
    host=$rt/zorn-host
    platform=runtime/platform/base.zornplatform.json
    skill=skill/zorn/SKILL.md
    [ -f runtime/include/zorn_rt.h ] || die "run from the repository root"
    [ -x "$cli" ] || die "$cli is not built (make install-build)"
    [ -x "$host" ] || die "$host is not built (make install-build)"
    # Without its record the production host refuses every cell (runtime/qualification/README.md).
    [ -f "$host.profile" ] || die "$host is not qualified: no $host.profile (see $rt/zorn-host.evidence.json)"
    [ -f "$rt/zorn-host.evidence.json" ] || die "no qualification evidence $rt/zorn-host.evidence.json"
    # The installed platform data must describe the installed host.
    actual=$("$host" --print-platform) || die "$host --print-platform failed"
    [ "$actual" = "$(cat "$platform")" ] || die "$host does not implement $platform; rebuild the runtime"
    [ -f "$skill" ] || die "no agent skill $skill"
    # The standard library, file by file; names are whitespace-free so the manifest stays readable.
    libfiles=$(cd stdlib && find . -type f ! -name '.*' | sed 's|^\./||' | LC_ALL=C sort)
    libdirs=$(cd stdlib && find . -mindepth 1 -type d | sed 's|^\./||' | LC_ALL=C sort)
    [ -n "$libfiles" ] || die "no standard library in stdlib/"
    if printf '%s\n%s\n' "$libfiles" "$libdirs" | grep -q '[[:space:]]'; then
        die "a standard library path contains whitespace"
    fi
    # Opt-in skill registration: checked here, before anything is written.
    link=
    if [ -n "${SKILLS_DIR:-}" ]; then
        case $SKILLS_DIR in /*) ;; *) die "SKILLS_DIR must be an absolute path: $SKILLS_DIR" ;; esac
        [ -z "${DESTDIR:-}" ] || die "SKILLS_DIR registers a skill on this machine; it cannot be combined with DESTDIR"
        link=${SKILLS_DIR%/}/zorn
        if { [ -e "$link" ] || [ -L "$link" ]; } && ! ours "$link"; then
            die "$link already exists and is not the zorn skill link to $skill_target; not overwritten"
        fi
        [ ! -e "$SKILLS_DIR" ] || [ -d "$SKILLS_DIR" ] || die "SKILLS_DIR is not a directory: $SKILLS_DIR"
    fi

    # Directories this install creates, parents first, merged with those a previous install made.
    created=
    if [ -f "$manifest" ]; then
        created=$(sed -n 's/^dir //p' "$manifest")
    fi
    if [ ! -d "$root" ]; then
        mkdir -p "$root"
        created="$created
."
    fi
    for d in bin share share/zorn share/zorn/platform share/zorn/skill share/zorn/skill/zorn share/zorn/stdlib \
        $(printf '%s\n' "$libdirs" | sed 's|^|share/zorn/stdlib/|'); do
        if [ ! -d "$root/$d" ]; then
            mkdir -p "$root/$d"
            created="$created
$d"
        fi
    done

    tmp=$root/share/zorn/.install-manifest.$$
    trap 'rm -f "$tmp"' EXIT
    {
        echo "# zorn install manifest: file SHA-256 PATH | dir PATH (relative to the prefix)"
        printf '%s\n' "$created" | awk 'NF && !seen[$0]++ { print "dir " $0 }'
    } >"$tmp"

    put() { # put MODE SOURCE DEST: temporary file + rename, then record its hash
        mode=$1 src=$2 dest=$3
        part=$root/$(dirname "$dest")/.$(basename "$dest").$$
        install -m "$mode" "$src" "$part"
        mv -f "$part" "$root/$dest"
        echo "file $(hash_of "$root/$dest") $dest" >>"$tmp"
    }
    # The record before the host and the host before the CLI: an interrupted install never leaves
    # a new CLI starting an unqualified host.
    put 0644 "$host.profile" bin/zorn-host.profile
    put 0755 "$host" bin/zorn-host
    put 0644 "$rt/zorn-host.evidence.json" share/zorn/zorn-host.evidence.json
    put 0644 "$platform" share/zorn/platform/base.zornplatform.json
    put 0644 "$skill" share/zorn/skill/zorn/SKILL.md
    while IFS= read -r f; do
        [ -z "$f" ] || put 0644 "stdlib/$f" "share/zorn/stdlib/$f"
    done <<EOF
$libfiles
EOF
    put 0755 "$cli" bin/zorn

    # The skill link: a previous registration is kept while it is still ours, and a new one is
    # added after the skill it points at is in place.
    if [ -f "$manifest" ]; then
        while read -r kind a b; do
            case $kind in
                link) [ "$b" = "$link" ] || ! ours "$b" || echo "link $a $b" >>"$tmp" ;;
                linkdir) echo "linkdir $a $b" >>"$tmp" ;;
            esac
        done <"$manifest"
    fi
    if [ -n "$link" ]; then
        missing=
        d=${SKILLS_DIR%/}
        while [ ! -d "$d" ]; do
            missing="$d
$missing"
            d=$(dirname "$d")
        done
        printf '%s' "$missing" | while IFS= read -r d; do
            [ -n "$d" ] || continue
            mkdir "$d" || exit 1
            echo "linkdir skill $d" >>"$tmp"
        done
        if ! ours "$link"; then
            ln -s "$skill_target" "$link.$$"
            mv -fT "$link.$$" "$link"
        fi
        echo "link skill $link" >>"$tmp"
    fi
    mv -f "$tmp" "$manifest"
    trap - EXIT
    echo "zorn: installed in $root"
    [ -z "$link" ] || echo "zorn: registered the agent skill as $link"
    case ":${PATH:-}:" in
        *":$prefix/bin:"*) ;;
        *) [ -n "${DESTDIR:-}" ] || echo "zorn: add $prefix/bin to PATH to run zorn" ;;
    esac
}

case $action in
    install) do_install ;;
    uninstall) do_uninstall ;;
    *) usage ;;
esac
