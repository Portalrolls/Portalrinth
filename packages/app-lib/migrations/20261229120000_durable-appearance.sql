-- Appearance choices that used to live in the webview's local storage, which
-- a webview reset wipes: kept next to the other settings from now on. NULL
-- means "not written yet"; the interface migrates its stored copy then.
ALTER TABLE settings
ADD COLUMN background_page_shade INTEGER;
ALTER TABLE settings
ADD COLUMN background_header_shade INTEGER;
ALTER TABLE settings
ADD COLUMN winter_snow INTEGER;
ALTER TABLE settings
ADD COLUMN saved_themes_json TEXT;
