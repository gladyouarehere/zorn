"""Recursive depth(2000) in checked Zorn versus C17, ns per top-level invocation."""
import importlib.util
from pathlib import Path

spec = importlib.util.spec_from_file_location("calls_tree_case", Path(__file__).with_name("calls-tree.py"))
case = importlib.util.module_from_spec(spec)
spec.loader.exec_module(case)
prepare, sample, check = case.prepare, case.sample, case.check
