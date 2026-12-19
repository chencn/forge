# 在首次提示符前加载 Python 环境：用户为项目选择的环境（`__winc_python_env`），没有选择时为启动
# 目录中的 `.venv`、`venv`。只读取文件属性，不执行项目中的激活脚本；conda 环境在用户配置了
# `conda` 命令时交给 `conda activate`。由 fish 的集成脚本读取；本文件由 winc 生成。

function __winc_activate_python
    # 已有活动的环境时只换上用户选择的环境，不加载自动找到的。
    if test -z "$__winc_python_env"
        test -z "$VIRTUAL_ENV"; and test -z "$CONDA_PREFIX"; or return
    end
    set -l roots "$__winc_python_root/.venv" "$__winc_python_root/venv"
    test -n "$__winc_python_env"; and set roots "$__winc_python_env"
    for root in $roots
        test -f "$root/bin/python"; and test -x "$root/bin/python"; or continue
        set -l name (string replace -r '.*/' '' -- "$root")
        if not test -f "$root/pyvenv.cfg"
            test -d "$root/conda-meta"; or continue
            if type -q conda
                conda activate "$root"
                break
            end
            string match -q -- '*/envs/*' "$root"; or set name base
        end
        set -g _OLD_VIRTUAL_PATH $PATH
        if set -q PYTHONHOME
            set -g _OLD_VIRTUAL_PYTHONHOME "$PYTHONHOME"
            set -e PYTHONHOME
        end
        if test -f "$root/pyvenv.cfg"
            set -g __winc_python_kind venv
            set -gx VIRTUAL_ENV "$root"
            set -gx VIRTUAL_ENV_PROMPT "($name) "
        else
            set -g __winc_python_kind conda
            set -gx CONDA_PREFIX "$root"
            set -gx CONDA_DEFAULT_ENV "$name"
        end
        set -gx PATH "$root/bin" $PATH
        if test -z "$VIRTUAL_ENV_DISABLE_PROMPT"
            set -g __winc_python_prompt "($name) "
            functions -c fish_prompt _old_virtual_fish_prompt
            function fish_prompt
                printf '%s' "$__winc_python_prompt"
                _old_virtual_fish_prompt
            end
        end
        function deactivate
            set -gx PATH $_OLD_VIRTUAL_PATH
            set -e _OLD_VIRTUAL_PATH
            if set -q _OLD_VIRTUAL_PYTHONHOME
                set -gx PYTHONHOME "$_OLD_VIRTUAL_PYTHONHOME"
                set -e _OLD_VIRTUAL_PYTHONHOME
            end
            if functions -q _old_virtual_fish_prompt
                functions -e fish_prompt
                functions -c _old_virtual_fish_prompt fish_prompt
                functions -e _old_virtual_fish_prompt
            end
            if test "$__winc_python_kind" = conda
                set -e CONDA_PREFIX CONDA_DEFAULT_ENV
            else
                set -e VIRTUAL_ENV VIRTUAL_ENV_PROMPT
            end
            set -e __winc_python_kind __winc_python_prompt
            if test "$argv[1]" != nondestructive
                functions -e deactivate
            end
        end
        break
    end
end
__winc_activate_python
functions -e __winc_activate_python
set -e __winc_python_root __winc_python_env
