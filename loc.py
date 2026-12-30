import sys,glob,re
tot=[0,0,0]
for c in ('baml_compiler2_hir','baml_compiler2_hir_ty'):
    t=[0,0,0]
    for f in glob.glob(f'{sys.argv[1]}/baml_language/crates/{c}/src/**/*.rs',recursive=True):
        L=open(f).read().split('\n')[:-1]
        cut=next((i for i,l in enumerate(L) if l=='#[cfg(test)]' and re.match(r'mod \w+ \{',L[i+1] if i+1<len(L) else '')),len(L))
        code=lambda X:sum(1 for l in X if l.strip() and not l.strip().startswith('//'))
        t[0]+=len(L);t[1]+=code(L[:cut]);t[2]+=code(L[cut:])
    print(c,'total %d code %d inline-test-code %d'%tuple(t)); tot=[a+b for a,b in zip(tot,t)]
print('BOTH total %d code %d inline-test-code %d'%tuple(tot))
