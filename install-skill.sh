#!/usr/bin/env bash
set -euo pipefail

usage() {
    cat <<'HELP'
Usage: ./install-skill.sh [--all] [--copy | --symlink] [--dry-run | --uninstall]

Install the Zorn skill for detected coding harnesses and in ~/.agents/skills.
  --all        Include every supported harness, even if it is not installed yet.
  --copy       Copy the skill so it works after the checkout is removed (default).
  --symlink    Link to the skill in this checkout.
  --dry-run    Show the destinations without changing files.
  --uninstall  Remove this installer's skills, including for undetected harnesses.
HELP
}

source_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")/skill/zorn" && pwd -P)
mode=copy
all=false
dry=false
uninstall=false
for opt in "$@"; do
    case $opt in
        --all) all=true ;;
        --copy) mode=copy ;;
        --symlink) mode=symlink ;;
        --uninstall) uninstall=true ;;
        --dry-run) dry=true ;;
        -h|--help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done

result=0
target() {
    local label=$1 dest=$2 detected=$3
    shift 3
    if [[ $all == false && $uninstall == false && $detected == false ]]; then
        local cmd found=false
        for cmd in "$@"; do
            if command -v "$cmd" >/dev/null; then found=true; break; fi
        done
        [[ $found == true ]] || return 0
    fi

    local file=$dest/SKILL.md marker=$dest/.zorn-skill.sha256
    if [[ $dry == true ]]; then
        printf '%s -> %s\n' "$label" "$dest"
        return
    fi

    # Only replace our own link or an unmodified copy. Other files belong to the user.
    if [[ -L $dest ]]; then
        local link
        link=$(readlink "$dest")
        if [[ $link != "$source_dir" ]]; then
            # make install SKILLS_DIR=... owns this link and records it for uninstall.
            if [[ $link == */share/zorn/skill/zorn && -f $file ]]; then
                echo "Already registered by make install: $dest"
                return
            fi
            echo "Keeping existing link: $dest" >&2
            [[ $uninstall == true ]] || result=1
            return
        fi
        if [[ $uninstall == true || $mode == copy ]]; then unlink "$dest"; fi
    elif [[ -e $dest ]]; then
        if [[ ! -f $marker || -L $marker || ! -f $file || -L $file ||
              $(cat "$marker") != "$(sha256sum < "$file")" ]]; then
            echo "Keeping existing skill: $dest" >&2
            [[ $uninstall == true ]] || result=1
            return
        fi
        if [[ $uninstall == true || $mode == symlink ]]; then
            if [[ $mode == symlink && $uninstall == false && -n $(find "$dest" -mindepth 1 -maxdepth 1 ! -name SKILL.md ! -name .zorn-skill.sha256 -print -quit) ]]; then
                echo "Keeping directory with additional files: $dest" >&2
                result=1
                return
            fi
            rm -- "$file" "$marker"
            rmdir --ignore-fail-on-non-empty "$dest"
        fi
    fi
    if [[ $uninstall == true ]]; then return; fi

    if [[ $mode == symlink ]]; then
        mkdir -p "$(dirname "$dest")"
        [[ -L $dest ]] || ln -s "$source_dir" "$dest"
    else
        mkdir -p "$dest"
        install -m 644 "$source_dir/SKILL.md" "$file"
        sha256sum < "$file" > "$marker"
    fi
    printf '%s -> %s\n' "$label" "$dest"
}

claude_dir=${CLAUDE_CONFIG_DIR:-}
if [[ -z $claude_dir && $(command -v claude) == */omarchy/agent-accounts/bin/claude ]] &&
   command -v omarchy-agent-account-home >/dev/null; then
    claude_dir=$(omarchy-agent-account-home claude) || claude_dir=
fi
claude_dir=${claude_dir:-$HOME/.claude}
codex_dir=${CODEX_HOME:-$HOME/.codex}
opencode_dir=${XDG_CONFIG_HOME:-$HOME/.config}/opencode
dsh_dir=${DSH_HOME:-$HOME/.dsh}
[[ $dsh_dir == *[![:space:]]* ]] || dsh_dir=$HOME/.dsh
case $dsh_dir in
    '~') dsh_dir=$HOME ;;
    '~/'*) dsh_dir=$HOME/${dsh_dir:2} ;;
esac

target Shared "$HOME/.agents/skills/zorn" true
harness() {
    local label=$1 root=$2 subdir=$3 detected=false
    shift 3
    if [[ -d $root ]]; then detected=true; fi
    target "$label" "$root/$subdir/zorn" "$detected" "$@"
}
if [[ -n ${CLAUDE_CONFIG_DIR:-} ]]; then
    target 'Claude Code' "$claude_dir/skills/zorn" true
else
    harness 'Claude Code' "$claude_dir" skills claude
fi
harness Codex "$codex_dir" skills codex
if [[ -d $HOME/.gemini/antigravity-cli ]]; then
    target Antigravity "$HOME/.gemini/config/skills/zorn" true
else
    harness Antigravity "$HOME/.gemini/config" skills agy antigravity
fi
harness 'Oh My Pi' "$HOME/.omp" agent/skills omp
harness Pi "$HOME/.pi" agent/skills pi
if [[ -d $HOME/.opencode ]]; then
    target OpenCode "$opencode_dir/skills/zorn" true
else
    harness OpenCode "$opencode_dir" skills opencode
fi
harness Cursor "$HOME/.cursor" skills cursor
harness Windsurf "$HOME/.codeium/windsurf" skills windsurf
harness 'DeepSeek Harness' "$dsh_dir" skills dsh
exit "$result"
