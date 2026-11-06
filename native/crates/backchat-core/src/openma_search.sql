WITH prose AS (
      SELECT id AS task_id, 0 AS seq, 'title' AS type, json_extract(data, '$.updatedAt') AS ts,
        json_extract(data, '$.title') AS text FROM tasks WHERE scope = ?
      UNION ALL
      SELECT t.id, COALESCE(e.seq, 0), json_extract(e.data, '$.type'), json_extract(t.data, '$.updatedAt'),
        CASE json_type(e.data, '$.content')
          WHEN 'text' THEN json_extract(e.data, '$.content')
          WHEN 'array' THEN (SELECT group_concat(CASE WHEN b.type = 'object' THEN
            COALESCE(json_extract(b.value, '$.text'), json_extract(b.value, '$.thinking'), '') ELSE '' END, '') FROM json_each(e.data, '$.content') b)
          ELSE COALESCE(json_extract(e.data, '$.thinking'), '') END
      FROM events e JOIN tasks t ON t.id = e.task_id
      WHERE t.scope = ? AND json_extract(e.data, '$.type') IN ('user.message', 'agent.message', 'agent.thinking')
    ) SELECT * FROM prose WHERE instr(lower(text), lower(?)) > 0 ORDER BY ts DESC, seq DESC LIMIT ?
