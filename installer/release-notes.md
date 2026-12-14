Bugfix release.

- Fixed the "refresh_token must be supplied" error. Spotify sometimes leaves the refresh token out when renewing a login, and Mintify then lost it after the first renewal.
- If your login really expires, Mintify now asks you to sign in again instead of showing the same error every 30 seconds.
- Spotify API errors are shown as short, readable messages and disappear on their own after a few seconds. The full answer still goes to mintify.log.
- New "Account" section in the settings with a log out button.
