SELECT t.id, count(*) AS n
FROM tasks t
WHERE t.status = 'done' -- finished
GROUP BY t.id
ORDER BY n DESC LIMIT 10;
