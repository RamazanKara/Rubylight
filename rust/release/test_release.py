"""Release packaging, signing, driver, and stream-check tests (split by topic under release_tests/)."""
import pathlib, sys, unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from release_tests.check_streams import (  # noqa: E402, F401
    CheckStreams,
    CheckStreamsGpuHang,
    CheckUnpublishedPackage,
    ReleasePowerShell,
    SmokeDefaults,
    ValidationEvidence,
)
from release_tests.credits_and_media import (  # noqa: E402, F401
    DemoContent,
    HostThirdPartyNotices,
    LinkCompare,
    MachineLoad,
    PortedCredits,
    ReceiverPath,
    SinkVolume,
    StreamArguments,
)
from release_tests.signing_and_drivers import (  # noqa: E402, F401
    DisplayDriverPolicy,
    DriverPackageVersion,
    GamepadDriverPolicy,
    OfflineDriver,
    Signing,
)
from release_tests.versions_and_service import (  # noqa: E402, F401
    NightjarNotes,
    PreviousService,
    ReleaseVersions,
    ServiceInputs,
    version_resource,
)


if __name__ == '__main__':
    unittest.main()
