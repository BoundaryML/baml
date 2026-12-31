function f(mut c: C, own  d : D) -> C lends mut { mut c } {
  borrow   x=c.x ; borrow  mut  y : int=c.y;
  borrow C{a,  mut b , e :mut f}=c;
  borrow [ mut first,.. , mut last ]=c.items else{return c}
  for(borrow   mut item in c.items){ g( mut   item,own d , name=own  c.x ) }
  if(borrow [mut a]=c.items){ drop   x ;}
  while(borrow mut z:Z=c.z){ drop z; }
  own list=[own  d, mut c.x,c];
  own object=C{x:own d,y :mut c.x};
  own entries={"a":own  d,"b" :mut c.x};
  match(c){
    borrow  mut  k:Circle=>  lend   k.x ,
    borrow C { a }|D { a }  => { lend a; }
    _=>1
  }
  assert.equal( ( binding_lifetime   c ).level , binding_lifetime c.x );
  // before the end
  lend   c.items[0]
}
