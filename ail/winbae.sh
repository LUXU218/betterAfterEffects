T=${RUNNER_TEMP//\\//}
cat > "$T/run-winbae.sh" <<'S'
. ail/common.sh; start winbae; bad=0; mkdir -p out/png
run build cargo build --locked --release -p bae || { say_out build; again; }
cp target/release/bae.exe out/
python - <<'P'
import subprocess, time, gzip
open('ail/data/bae-ai-layers/c1/cmp.aep','wb').write(gzip.open('ail/data/bae-ai-layers/c1/cmp.aep.gz').read())
rows=[l.split('\t') for l in open('ail/data/bae-ai-layers/c1/list.txt',encoding='utf-8').read().replace('\r','\n').split('\n') if '\t' in l]
t=time.time(); bad=0
for k,name in rows:
    r=subprocess.run(['out/bae.exe','--safe-mode','render','--comp',name,'--alpha','premultiplied','-o','out/png/bae_%s.png'%k,'ail/data/bae-ai-layers/c1/cmp.aep'],capture_output=True,text=True,encoding='utf-8',errors='replace')
    if r.returncode: bad+=1; print(k,name.encode('ascii','replace'),r.returncode,r.stderr[-300:].encode('ascii','replace'))
print('rendered',len(rows),'bad',bad,'in',round(time.time()-t),'s')
P
say_out 0
S
exec bash "$T/run-winbae.sh"
