// A stand-in for Ollama on this computer: node model.mjs <port> <log file>. One model, "stand-in".
// It answers by the first words of PageLamp's own instructions. What it writes has a word of its own
// (planword, explainword, noteword) and one thing PageLamp must take out. Every request is a line of
// the log, written before the answer. While a file "<log>.slow" is there, each answer stops for 20 s in
// the middle; a program that hangs up then is another line (kind "left"). While "<log>.slowlist" is there, so does the list
// of its models: PageLamp asks for that before a request.
import fs from 'node:fs';
import http from 'node:http';

const [port, file] = [Number(process.argv[2]), process.argv[3]];
fs.writeFileSync(file, '');
const day = (n) => { const d = new Date(Date.now() + n * 864e5); return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`; };

const written = (prompt) => {
  const ids = [...new Set(prompt.match(/(?:canvas|folder|ical):[^\s"'<>()]+\/course\/[^\s"'<>(),;]+/g) ?? [])], first = ids[0] ?? null;
  if (prompt.includes('plan their study time')) {
    const task = (course_id, kind, title, latest, minutes = 60, more = {}) => ({ course_id, kind, title, description: null, material_ids: [], minutes, priority: 'normal', earliest: null, latest: day(latest), ...more });
    return ['plan', { tasks: [
      task(first, 'review', 'Go over the planword notes', 2),
      task(first, 'prepare_deadline', 'Write the answers to Problem set 1', 2),
      task(null, 'review', 'Look back at the planword week', 5, 45)] }];
  }
  if (prompt.includes('You explain one week')) {
    const handles = [...prompt.matchAll(/<course_material id="(c\d+)"/g)].map((m) => m[1]);
    return ['explain', { sections: [{ heading: 'The explainword topic', paragraphs: [
      { text: 'Clay is fired twice (explainword).', citations: handles.slice(0, 2) },
      { text: 'Nothing backs this unbackedword.', citations: ['c999'] }] }],
      check_questions: ['Why is clay fired twice?', 'What does a glaze do?'] }];
  }
  if (prompt.includes('You write a short weekly note')) return ['note', {
    note: 'Problem set 1 is due soon. The noteword week is a good one to catch up.',
    focus: [{ text: 'Go over the noteword lecture', course_id: first }, { text: 'Start Problem set 1', course_id: first }] }];
  return ['other', { ok: true }];
};

http.createServer((q, r) => {
  let raw = '';
  q.on('data', (c) => { raw += c; });
  q.on('end', () => {
    const body = raw ? JSON.parse(raw) : null, prompt = (body?.messages ?? []).map((m) => m.content).join('\n');
    const [kind, answer] = q.method === 'POST' ? written(prompt) : ['', null];
    fs.appendFileSync(file, `${JSON.stringify({ at: new Date().toISOString(), method: q.method, path: q.url, kind, prompt })}\n`);
    const json = (status, value) => { r.writeHead(status, { 'content-type': 'application/json' }); r.end(JSON.stringify(value)); };
    if (q.method === 'GET') return void setTimeout(() => json(200, q.url === '/api/version' ? { version: '0.0.0' } : { models: [{ name: 'stand-in', model: 'stand-in' }] }), fs.existsSync(`${file}.slowlist`) ? 20000 : 0);
    if (q.url !== '/api/chat') return json(404, { error: 'not found' });
    const line = (more) => `${JSON.stringify({ model: 'stand-in', created_at: new Date().toISOString(), ...more })}\n`, text = JSON.stringify(answer);
    r.writeHead(200, { 'content-type': 'application/x-ndjson' });
    r.write(line({ message: { role: 'assistant', content: text.slice(0, 40) }, done: false }));
    const rest = setTimeout(() => {
      r.write(line({ message: { role: 'assistant', content: text.slice(40) }, done: false }));
      r.end(line({ message: { role: 'assistant', content: '' }, done: true, done_reason: 'stop', prompt_eval_count: 3000, eval_count: 400 }));
    }, fs.existsSync(`${file}.slow`) ? 20000 : 50);
    r.on('close', () => { if (!r.writableEnded) { clearTimeout(rest); fs.appendFileSync(file, `${JSON.stringify({ at: new Date().toISOString(), method: 'POST', path: q.url, kind: 'left', prompt: kind })}\n`); } });
  });
}).listen(port, '127.0.0.1');
