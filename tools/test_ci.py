"""CI workflow, filter, mirror, and release tests (split by topic under tools/ci_tests/)."""
import pathlib, sys, unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from ci_tests.common import CACHE_KEYS, cache_key  # noqa: E402, F401
from ci_tests.filters import Filters  # noqa: E402, F401
from ci_tests.mirror import MirrorWorkflows  # noqa: E402, F401
from ci_tests.release import ReleaseWorkflows  # noqa: E402, F401
from ci_tests.watch import Watch, WorkflowDoctests  # noqa: E402, F401
from ci_tests.workflows import (  # noqa: E402, F401
    ForkWorkflows,
    NightjarAutomationScripts,
    NightjarPlayWorkflow,
    NightjarProfiles,
    PullRequestRunners,
    WorkflowDependencies,
)


if __name__ == '__main__':
    unittest.main()
