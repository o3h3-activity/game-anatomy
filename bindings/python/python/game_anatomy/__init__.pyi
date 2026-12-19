from os import PathLike
from typing import Final, NotRequired, TypedDict


class _GameInfo(TypedDict):
    platform: str
    serial: str | None
    identity_md5: str
    retroachievements_platform_id: int
    file_crc32: NotRequired[str]
    file_md5: NotRequired[str]


SUPPORTED_PLATFORMS: Final[tuple[str, ...]]


def generate_hash(path: str | PathLike[str], *, platform: str | None = ...) -> str: ...

def game_info(path: str | PathLike[str], *, platform: str | None = ...) -> _GameInfo: ...
