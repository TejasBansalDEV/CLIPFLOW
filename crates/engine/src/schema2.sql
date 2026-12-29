-- 1.1: sources report their own trouble, finds are rated again with current trends, only 7 and up are offered.
UPDATE jobs SET state='dismissed' WHERE state='failed' AND kind IN ('check_source','sync');
UPDATE items SET status='new',score=NULL WHERE status='scored';
UPDATE brands SET min_score=70 WHERE min_score<70;
DELETE FROM settings WHERE key='last:sync';
