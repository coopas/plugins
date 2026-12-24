import { execFileSync } from 'node:child_process';
import { appendFileSync, existsSync, readdirSync } from 'node:fs';

const base = process.env.BASE;
const diff = base && !/^0+$/.test(base)
  ? execFileSync('git', ['diff','--name-only','-z',base,'HEAD'], {encoding:'utf8'}).split('\0')
  : ['Cargo.lock'];
const changed = diff.filter(f => f && !f.endsWith('.md'));
const shared = changed.some(f => /^(Cargo\.(toml|lock)|rust-toolchain.toml|\.cargo\/)/.test(f));
const plan = ['feather'].filter(name => existsSync(name + '/Cargo.toml')).flatMap(name => {
  if (!/^[a-z][a-z0-9-]{0,63}$/.test(name)) throw Error('Invalid plugin name');
  const own = changed.some(f => f.startsWith(name + '/'));
  return own || shared ? [{name, native:existsSync(name+'/native/Cargo.toml'), own}] : [];
});
appendFileSync(process.env.GITHUB_OUTPUT, 'plugins=' + JSON.stringify(plan) + '\n');
