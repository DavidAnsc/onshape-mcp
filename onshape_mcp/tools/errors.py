"""Shared wording for errors from Onshape."""

import httpx


def is_rate_limited(error: BaseException) -> bool:
    """Whether Onshape refused a request because too many were made."""
    return isinstance(error, httpx.HTTPStatusError) and error.response.status_code == 429


def describe_error(error: BaseException) -> str:
    """Say what went wrong, including when requests are accepted again if that is known."""
    if not isinstance(error, httpx.HTTPStatusError):
        return str(error) or type(error).__name__
    if is_rate_limited(error):
        wait = error.response.headers.get("Retry-After", "")
        when = f"; it resets in about {int(wait) / 3600:.1f} hours" if wait.isdigit() else ""
        return f"Onshape's request limit is used up{when}"
    return f"API returned {error.response.status_code}: {error.response.text[:300]}"
