"""兼容旧构建入口。统一使用固定摘要和可执行文件架构校验。"""
import runpy
from pathlib import Path
runpy.run_path(str(Path(__file__).with_name("prepare-core.py")), run_name="__main__")
