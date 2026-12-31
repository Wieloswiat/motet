-- A watch or a mail preference does not request mention alerts.
ALTER TABLE service.inbox_preferences ADD COLUMN mentions boolean NOT NULL DEFAULT false;
