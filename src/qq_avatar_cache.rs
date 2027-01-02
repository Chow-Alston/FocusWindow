//! Local, read-only QQ NT avatar matching. No login database, credentials, or process injection.
use std::{collections::{BTreeMap, BTreeSet}, fs, io::{Read,Write}, path::{Path,PathBuf}, sync::{Mutex,OnceLock}, time::{Duration,Instant,UNIX_EPOCH}};
use serde::{Deserialize,Serialize};
const MAX_BYTES:u64=8*1024*1024;
const MAX_FILES:usize=12000;
const GRID:usize=16;
const INDEX_VERSION:u32=1;
const LIMIT:f32=0.090;
const MARGIN:f32=0.032;

// Local-only, bounded diagnostics. Do not log account numbers, paths, hashes, or pixels.
pub fn diagnostic(message:&str){
    #[cfg(not(test))] {
        static LOCK:Mutex<()>=Mutex::new(());
        let Ok(_guard)=LOCK.lock() else{return};
        let Some(dir)=std::env::var_os("LOCALAPPDATA").map(PathBuf::from).map(|p|p.join("FocusWindow")) else{return};
        if fs::create_dir_all(&dir).is_err(){return;}
        let p=dir.join("qq-avatar-diagnostic.log");
        if fs::metadata(&p).is_ok_and(|m|m.len()>128*1024){let _=fs::remove_file(&p);}
        if let Ok(mut f)=fs::OpenOptions::new().create(true).append(true).open(p){
            let now=std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0,|t|t.as_secs());
            let _=writeln!(f,"{now} {message}");
        }
    }
    #[cfg(test)] let _=message;
}

fn resource(name:&str)->Option<(bool,String)> {
    let (prefix,hash)=name.split_once('_')?;
    // QQ also stores the same resources with explicit image suffixes.
    let hash=hash.rsplit_once('.').filter(|(_,ext)|matches!(ext.to_ascii_lowercase().as_str(),"jpg"|"jpeg"|"png"|"webp"|"bmp")).map_or(hash,|(stem,_)|stem);
    if !matches!(prefix,"b"|"s") || hash.len()!=32 || !hash.bytes().all(|b|b.is_ascii_hexdigit()) {return None;}
    Some((prefix=="b",hash.to_ascii_lowercase()))
}
fn image_header(b:&[u8])->bool {
    b.starts_with(&[0xff,0xd8,0xff]) || b.starts_with(b"\x89PNG\r\n\x1a\n")
        || b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a")
        || (b.starts_with(b"RIFF") && b.get(8..12)==Some(b"WEBP".as_slice()))
        || b.starts_with(b"BM")
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
struct Feature { colors:Vec<u8> }
impl Feature {
    fn valid(&self)->bool {self.colors.len()==sample_cells().count()*3}
}
fn sample_cells()->impl Iterator<Item=(usize,usize)> {
    (0..GRID).flat_map(|y|(0..GRID).map(move |x|(x,y))).filter(|&(x,y)|{
        let a=(x as f32+0.5)/GRID as f32*2.0-1.0;
        let b=(y as f32+0.5)/GRID as f32*2.0-1.0;
        // Ignore corners and the bottom-right QQ status indicator, even for square source images.
        a*a+b*b<=0.76*0.76 && !(a>0.29 && b>0.29)
    })
}
fn feature(w:usize,h:usize,pixels:&[u8])->Option<Feature>{
    if w.min(h)<18 || w.max(h)>4096 || pixels.len()!=w.checked_mul(h)?.checked_mul(4)? {return None;}
    let side=w.min(h);
    let ox=(w-side)/2;let oy=(h-side)/2;
    let mut colors=Vec::new();
    let mut lo=255u8;let mut hi=0u8;
    for (x,y) in sample_cells() {
        let (l,r)=(x*side/GRID,((x+1)*side/GRID).max(x*side/GRID+1));
        let (t,b)=(y*side/GRID,((y+1)*side/GRID).max(y*side/GRID+1));
        let mut rgb=[0u32;3];let mut n=0u32;
        for yy in t..b {for xx in l..r {
            let p=((oy+yy)*w+ox+xx)*4;
            let a=pixels[p+3] as u32;
            if a<220 {continue;}
            for k in 0..3 {rgb[k]+=(pixels[p+k] as u32*255/a).min(255);}
            n+=1;
        }}
        if n==0 {return None;}
        let c=rgb.map(|v|(v/n) as u8);
        let gray=luma(&c);
        lo=lo.min(gray);hi=hi.max(gray);
        colors.extend(c);
    }
    // Blank or nearly flat reference is not an identity.
    (hi.saturating_sub(lo)>=28).then_some(Feature{colors})
}
fn luma(p:&[u8])->u8 {((29*p[0] as u32+150*p[1] as u32+77*p[2] as u32)>>8) as u8}
fn distance(a:&Feature,b:&Feature)->f32{
    if !a.valid()||!b.valid(){return 1.0;}
    let n=a.colors.len()/3;
    let avg=|f:&Feature|f.colors.chunks_exact(3).map(|p|luma(p) as f32).sum::<f32>()/n as f32;
    let (ma,mb)=(avg(a),avg(b));
    let mut rgb=0f32;let mut shape=0f32;let mut bits=0f32;
    for (x,y) in a.colors.chunks_exact(3).zip(b.colors.chunks_exact(3)){
        rgb+=x.iter().zip(y).map(|(&p,&q)|p.abs_diff(q) as f32).sum::<f32>()/765.0;
        let (p,q)=(luma(x) as f32-ma,luma(y) as f32-mb);
        shape+=(p-q).abs()/255.0;
        // Average perceptual hash over the normalized circular region; near-mean bits are unstable.
        if p.abs()>8.0 && q.abs()>8.0 && p.signum()!=q.signum(){bits+=1.0;}
    }
    (0.60*rgb+0.30*shape+0.10*bits)/n as f32
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
struct Stamp{len:u64,sec:u64,nano:u32}
fn stamp(p:&Path)->Option<Stamp>{
    let m=fs::symlink_metadata(p).ok()?;
    if !m.file_type().is_file()||m.len()==0||m.len()>MAX_BYTES{return None;}
    let t=m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(Stamp{len:m.len(),sec:t.as_secs(),nano:t.subsec_nanos()})
}
fn read_image(p:&Path)->Option<Vec<u8>>{
    let before=stamp(p)?;
    let mut b=Vec::new();
    fs::File::open(p).ok()?.take(MAX_BYTES+1).read_to_end(&mut b).ok()?;
    if b.len() as u64!=before.len||stamp(p)?!=before||!image_header(&b){return None;}
    Some(b)
}
#[derive(Clone,Serialize,Deserialize)]
struct Entry{stamp:Stamp,hash:String,big:bool,side:u32,feature:Option<Feature>}
#[derive(Clone,Serialize,Deserialize)]
struct Mapping{path:PathBuf,stamp:Stamp,hash:String}
#[derive(Default,Serialize,Deserialize)]
struct Disk{version:u32,entries:BTreeMap<PathBuf,Entry>,accounts:BTreeMap<String,Mapping>}
#[derive(Default)]
struct Cache{disk:Disk,roots:Vec<PathBuf>,last:Option<Instant>,complete:bool}
#[cfg(not(test))]
fn state_path()->Option<PathBuf>{Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("FocusWindow").join("qq-avatar-index-v1.json"))}
#[cfg(test)]
fn state_path()->Option<PathBuf>{None}
fn read_state()->Disk{
    let Some(p)=state_path() else{return Disk::default()};
    let mut b=Vec::new();
    if fs::File::open(p).and_then(|f|f.take(32*1024*1024).read_to_end(&mut b)).is_err(){return Disk::default();}
    serde_json::from_slice::<Disk>(&b).ok().filter(|d|d.version==INDEX_VERSION&&d.entries.len()<=MAX_FILES&&d.accounts.len()<=256).unwrap_or_default()
}
fn save_state(d:&Disk){
    let Some(p)=state_path() else{return};
    let Some(parent)=p.parent() else{return};
    if fs::create_dir_all(parent).is_err(){return;}
    let tmp=p.with_extension("tmp");
    if let Ok(mut f)=fs::File::create(&tmp){
        if serde_json::to_writer(&mut f,d).is_ok()&&f.flush().is_ok(){
            drop(f);
            // std::fs::rename replaces files on Windows. A failed write keeps the old index.
            let _=fs::rename(&tmp,&p);
        }
    }
}
// Only visit expected avatar/user directories. Never open account databases.
fn subdirs(p:&Path)->Vec<PathBuf>{
    fs::read_dir(p).ok().into_iter().flatten().filter_map(Result::ok)
        .filter(|e|e.file_type().is_ok_and(|t|t.is_dir()&&!t.is_symlink()))
        .map(|e|e.path()).take(512).collect()
}
fn user_dirs(roots:&[PathBuf])->Vec<PathBuf>{
    let mut dirs=BTreeSet::new();
    for root in roots{
        for p in std::iter::once(root.clone()).chain(subdirs(root)){
            for q in [p.clone(),p.join("nt_qq")]{
                let d=q.join("nt_data").join("avatar").join("user");
                if d.is_dir(){if let Ok(c)=d.canonicalize(){dirs.insert(c);}}
            }
            if p.ends_with(Path::new("avatar").join("user"))&&p.is_dir(){if let Ok(c)=p.canonicalize(){dirs.insert(c);}}
        }
    }
    dirs.into_iter().collect()
}
fn discover_files(dirs:&[PathBuf])->Option<BTreeMap<PathBuf,(bool,String,Stamp)>>{
    let mut out=BTreeMap::new();
    for d in dirs{
        for bucket in fs::read_dir(d).ok()?{
            let bucket=bucket.ok()?;
            if !bucket.file_type().ok()?.is_dir(){continue;}
            let name=bucket.file_name().to_string_lossy().to_ascii_lowercase();
            if name.len()!=2||!name.bytes().all(|b|b.is_ascii_hexdigit()){continue;}
            for entry in fs::read_dir(bucket.path()).ok()?{
                let entry=entry.ok()?;
                let Some((big,hash))=resource(&entry.file_name().to_string_lossy()) else{continue};
                if !hash.starts_with(&name){continue;}
                let p=entry.path();
                if let Some(st)=stamp(&p){
                    out.insert(p,(big,hash,st));
                    if out.len()>MAX_FILES{return None;}
                }
            }
        }
    }
    Some(out)
}
fn decode(p:&Path)->Option<(u32,u32,Vec<u8>)>{
    let bytes=read_image(p)?;
    unsafe{crate::ui::decode_png_premul(&bytes)}
}
fn refresh(cache:&mut Cache,roots:Vec<PathBuf>){
    if cache.roots==roots && cache.last.is_some_and(|t|t.elapsed()<Duration::from_secs(60)){return;}
    cache.roots=roots;
    cache.last=Some(Instant::now());
    cache.complete=false;
    let dirs=user_dirs(&cache.roots);
    let Some(files)=discover_files(&dirs) else{diagnostic("scan rejected: unreadable or over file limit");return};
    if dirs.is_empty(){diagnostic("scan rejected: no QQ avatar/user directory discovered");return;}
    diagnostic(&format!("scan roots={} avatar_dirs={} files={}",cache.roots.len(),dirs.len(),files.len()));
    let mut next=BTreeMap::new();
    for (path,(big,hash,st)) in files{
        let e=cache.disk.entries.remove(&path).filter(|e|e.stamp==st&&e.hash==hash&&e.big==big&&e.feature.as_ref().is_none_or(Feature::valid))
            .unwrap_or_else(||{
                let decoded=decode(&path);
                let side=decoded.as_ref().map_or(0,|(w,h,_)|(*w).min(*h));
                let f=decoded.and_then(|(w,h,p)|feature(w as usize,h as usize,&p));
                Entry{stamp:st,hash,big,side,feature:f}
            });
        next.insert(path,e);
    }
    cache.disk.entries=next;
    diagnostic(&format!("index usable={} hd={}",cache.disk.entries.values().filter(|e|e.feature.is_some()).count(),cache.disk.entries.values().filter(|e|e.big&&e.side>=128&&e.feature.is_some()).count()));
    let entries=&cache.disk.entries;
    cache.disk.accounts.retain(|_,m|entries.get(&m.path).is_some_and(|e|e.big&&e.hash==m.hash&&e.stamp==m.stamp));
    cache.disk.version=INDEX_VERSION;
    cache.complete=true;
    save_state(&cache.disk);
}
// Count competing resource identifiers, not copies in different account folders.
// The large image itself must independently agree with the reference; a shared
// identifier is not sufficient if stale copies contain conflicting pixels.
fn choose<'a>(reference:&Feature,entries:&'a BTreeMap<PathBuf,Entry>)->Option<(&'a PathBuf,&'a Entry)>{
    let mut groups:BTreeMap<&str,Vec<(&PathBuf,&Entry,f32)>>=BTreeMap::new();
    for (p,e) in entries{
        if let Some(f)=&e.feature{
            groups.entry(&e.hash).or_default().push((p,e,distance(reference,f)));
        }
    }
    let mut ranked=Vec::new();
    for (_,g) in groups{
        let best=g.iter().map(|(_,_,d)|*d).fold(1.0,f32::min);
        // Include small-only resources in ambiguity scoring, even when they cannot upgrade.
        let big=g.iter().filter(|(_,e,d)|e.big&&e.side>=128&&*d<=LIMIT)
            .min_by(|a,b|b.1.side.cmp(&a.1.side).then_with(||a.2.total_cmp(&b.2)));
        let selected=big.and_then(|(p,e,d)|{
            if g.iter().any(|(_,other,_)| other.big&&other.feature.as_ref().zip(e.feature.as_ref()).is_some_and(|(a,b)|distance(a,b)>LIMIT)){
                None
            }else{Some((*p,*e,*d))}
        });
        ranked.push((best,selected));
    }
    ranked.sort_by(|a,b|a.0.total_cmp(&b.0));
    let (score,chosen)=ranked.first()?;
    let second=ranked.get(1).map_or(1.0,|(s,_)|*s);
    diagnostic(&format!("match resources={} best={:.4} runner_up={:.4} hd_available={}",ranked.len(),score,second,chosen.is_some()));
    let (p,e,d)=(*chosen)?;
    if *score>LIMIT||d>LIMIT||ranked.get(1).is_some_and(|(second,_)|*second-*score<MARGIN||*second-d<MARGIN){diagnostic("match rejected: confidence or ambiguity");return None;}
    Some((p,e))
}
fn safe_mapping(m:&Mapping,entries:&BTreeMap<PathBuf,Entry>)->bool{
    entries.get(&m.path).is_some_and(|e|e.big&&e.side>=128&&e.hash==m.hash&&e.stamp==m.stamp)
        && stamp(&m.path).as_ref()==Some(&m.stamp)
}
fn reference_feature(side:usize,pixels:&[u8])->Option<Feature>{
    let mut opaque=pixels.to_vec();
    for p in opaque.chunks_exact_mut(4){p[3]=255;}
    feature(side,side,&opaque)
}
pub fn reference_matches(reference:(usize,&[u8]),candidate:(usize,&[u8]))->bool{
    reference_feature(reference.0,reference.1).zip(reference_feature(candidate.0,candidate.1))
        .is_some_and(|(a,b)|distance(&a,&b)<=LIMIT)
}
// The user's own previously chosen local image is explicit confirmation, not
// inferred ownership from an account directory. Only use it with a fresh live
// avatar sample and a stable account key; never resolve unrelated ambiguous IDs.
pub fn confirmed_source(path:&Path,reference:(usize,&[u8]))->Option<(u32,u32,Vec<u8>)>{
    let name=path.file_name()?.to_str()?;
    let stem=name.strip_suffix(".jpg").or_else(||name.strip_suffix(".jpeg"))
        .or_else(||name.strip_suffix(".png")).unwrap_or(name);
    if !resource(stem)?.0 {return None;}
    let image=decode(path)?;
    if image.0.min(image.1)<128{return None;}
    let observed=reference_feature(reference.0,reference.1)?;
    let source=feature(image.0 as usize,image.1 as usize,&image.2)?;
    if distance(&observed,&source)>LIMIT{return None;}
    diagnostic(&format!("source=user_confirmed_native_copy {}x{}",image.0,image.1));
    Some(image)
}
pub fn local_avatar(roots:Vec<PathBuf>,number:Option<&str>,fresh_identity:bool,reference:Option<(usize,&[u8])>)->Option<(u32,u32,Vec<u8>)>{
    static CACHE:OnceLock<Mutex<Cache>>=OnceLock::new();
    let mut cache=CACHE.get_or_init(||Mutex::new(Cache{disk:read_state(),..Default::default()})).lock().ok()?;
    refresh(&mut cache,roots);
    if !cache.complete{return None;}
    let number=number.filter(|n|(5..=12).contains(&n.len())&&n.bytes().all(|b|b.is_ascii_digit()));
    // A fresh but invalid reference must not silently resurrect a stale mapping.
    let selected=if let Some((side,pixels))=reference {
        diagnostic(&format!("reference {}px stable_account={} new_identity={}",side,number.is_some(),fresh_identity));
        // GDI capture exposes BGRX (often zero alpha), unlike decoded cache files.
        let matched=reference_feature(side,pixels).and_then(|f|choose(&f,&cache.disk.entries))
            .map(|(p,e)|Mapping{path:p.clone(),stamp:e.stamp.clone(),hash:e.hash.clone()});
        if let Some(n)=number{
            // A previously known UIN is insufficient to assign a changed image:
            // the same HWND may have been reused by another login.
            let old=cache.disk.accounts.get(n);
            let unchanged=old.zip(matched.as_ref()).is_some_and(|(a,b)|a.path==b.path&&a.stamp==b.stamp);
            if !unchanged{
                cache.disk.accounts.remove(n);
                if fresh_identity{
                    if let Some(m)=&matched{if cache.disk.accounts.len()<256{cache.disk.accounts.insert(n.to_owned(),m.clone());}}
                }
                save_state(&cache.disk);
            }
        }
        matched?
    }else{
        diagnostic("no fresh window sample; checking previously confirmed mapping");
        cache.disk.accounts.get(number?)?.clone()
    };
    if !safe_mapping(&selected,&cache.disk.entries){return None;}
    let image=decode(&selected.path)?;
    if stamp(&selected.path)?!=selected.stamp{return None;}
    let current=feature(image.0 as usize,image.1 as usize,&image.2)?;
    let indexed=cache.disk.entries.get(&selected.path)?.feature.as_ref()?;
    if distance(&current,indexed)>0.015{return None;}
    diagnostic(&format!("source=local_cache {}x{}",image.0,image.1));
    Some(image)
}

 // WeChat uses a separate bounded cache of plain avatar files. No account
 // database, message directory, credential store or encrypted data is opened.
fn wechat_dirs(roots:&[PathBuf])->Vec<PathBuf>{
    let mut out=BTreeSet::new();
    for root in roots{
        for account in std::iter::once(root.clone()).chain(subdirs(root)){
            for rel in ["temp/head_image","head_imgs","head_image","FileStorage/HeadImg"]{
                let p=account.join(rel);
                if p.is_dir(){if let Ok(c)=p.canonicalize(){out.insert(c);}}
            }
        }
    }
    out.into_iter().collect()
}
#[derive(Default)]
struct WechatIndex{
    roots:Vec<PathBuf>,last:Option<Instant>,complete:bool,
    entries:BTreeMap<PathBuf,(Stamp,u32,Feature)>,
}
fn wechat_files(dirs:&[PathBuf])->Option<BTreeMap<PathBuf,Stamp>>{
    let mut files=BTreeMap::new();
    let mut pending:Vec<_>=dirs.iter().cloned().map(|p|(p,0usize)).collect();
    let mut seen=0usize;
    while let Some((dir,depth))=pending.pop(){
        for entry in fs::read_dir(dir).ok()?{
            let entry=entry.ok()?;seen+=1;
            if seen>6000{return None;}
            let ty=entry.file_type().ok()?;
            if ty.is_dir()&&depth<2{pending.push((entry.path(),depth+1));}
            else if ty.is_file(){
                if let Some(st)=stamp(&entry.path()){files.insert(entry.path(),st);}
            }
        }
    }
    Some(files)
}
fn wechat_refresh(index:&mut WechatIndex,roots:Vec<PathBuf>){
    if index.roots==roots&&index.last.is_some_and(|t|t.elapsed()<Duration::from_secs(120)){return;}
    index.roots=roots;index.last=Some(Instant::now());index.complete=false;
    let dirs=wechat_dirs(&index.roots);
    if dirs.is_empty(){diagnostic("WeChat no avatar directory");return;}
    let Some(files)=wechat_files(&dirs) else{diagnostic("WeChat avatar scan incomplete");return;};
    let mut next=BTreeMap::new();
    for (path,st) in files{
        if let Some(old)=index.entries.remove(&path).filter(|e|e.0==st){next.insert(path,old);continue;}
        if let Some((w,h,p))=decode(&path){
            if w.min(h)>=100&&w.max(h)<=w.min(h)*2 {
                if let Some(f)=feature(w as usize,h as usize,&p){next.insert(path,(st,w.min(h),f));}
            }
        }
    }
    index.entries=next;index.complete=true;
    diagnostic(&format!("WeChat usable avatar images={}",index.entries.len()));
}
fn wechat_choose<'a>(r:&Feature,entries:&'a BTreeMap<PathBuf,(Stamp,u32,Feature)>)->Option<&'a PathBuf>{
    let mut ranked:Vec<_>=entries.iter().map(|(p,(_,side,f))|(p,*side,f,distance(r,f))).collect();
    ranked.sort_by(|a,b|a.3.total_cmp(&b.3).then_with(||b.1.cmp(&a.1)));
    let best=ranked.first()?;
    if best.3>0.065{return None;}
    // Different crops or visually similar contacts are ambiguous. Identical
    // feature copies can represent the same image at different resolutions.
    if ranked.iter().skip(1).any(|c|c.3-best.3<0.035&&distance(c.2,best.2)>0.008){return None;}
    ranked.iter().filter(|c|c.3<=0.065&&distance(c.2,best.2)<=0.008)
        .max_by_key(|c|c.1).map(|c|c.0)
}
pub fn wechat_avatar(roots:Vec<PathBuf>,reference:(usize,&[u8]))->Option<(u32,u32,Vec<u8>)>{
    static INDEX:OnceLock<Mutex<WechatIndex>>=OnceLock::new();
    let f=reference_feature(reference.0,reference.1)?;
    let mut index=INDEX.get_or_init(||Mutex::new(WechatIndex::default())).lock().ok()?;
    wechat_refresh(&mut index,roots);
    if !index.complete{return None;}
    let path=wechat_choose(&f,&index.entries)?;
    let (st,_,expected)=index.entries.get(path)?;
    if stamp(path).as_ref()!=Some(st){return None;}
    let image=decode(path)?;
    if stamp(path).as_ref()!=Some(st){return None;}
    let observed=feature(image.0 as usize,image.1 as usize,&image.2)?;
    if distance(&observed,expected)>0.015{return None;}
    diagnostic(&format!("source=wechat_local {}x{}",image.0,image.1));
    Some(image)
}

#[cfg(test)]
mod tests{
    use super::*;
    fn pic(side:usize,variant:u8,circle:bool)->Vec<u8>{
        let mut p=Vec::new();
        for y in 0..side{for x in 0..side{
            let a=x*8/side;let b=y*8/side;
            let outside=(x as f32/side as f32-0.5).hypot(y as f32/side as f32-0.5)>0.48;
            let c=if circle&&outside{[0,0,0,0]}else{
                let k=((a*31+b*17+variant as usize*43*(a+1))%220) as u8;
                [k,k.wrapping_add(75),k.wrapping_add(151),255]
            };
            p.extend(c);
        }}p
    }
    fn entry(hash:&str,big:bool,side:usize,variant:u8)->Entry{
        Entry{stamp:Stamp{len:1,sec:1,nano:0},hash:hash.into(),big,side:side as u32,feature:feature(side,side,&pic(side,variant,false))}
    }
    #[test]fn qq_cache_header_and_resource(){
        assert!(image_header(&[255,216,255,0]));assert!(image_header(b"\x89PNG\r\n\x1a\n"));
        assert!(!image_header(b"SQLite format 3"));assert!(!image_header(b""));
        assert_eq!(resource("b_0123456789abcdef0123456789abcdef"),Some((true,"0123456789abcdef0123456789abcdef".into())));
        assert!(resource("s_0123456789abcdef0123456789abcdef").is_some());
        assert_eq!(resource("b_0123456789abcdef0123456789abcdef.jpg"),resource("b_0123456789abcdef0123456789abcdef"));
        assert_eq!(resource("b_0123456789abcdef0123456789abcdef.PNG"),resource("b_0123456789abcdef0123456789abcdef"));
        assert!(resource("b_0123456789abcdef0123456789abcdef.db").is_none());
        assert!(resource("b_../../secret").is_none());
    }
    #[test]fn qq_cache_match_circle_and_reject_ambiguity(){
        let f=feature(32,32,&pic(32,0,true)).unwrap();
        let mut entries=BTreeMap::new();
        entries.insert("small".into(),entry("a",false,100,0));
        entries.insert("large".into(),entry("a",true,640,0));
        entries.insert("large-copy".into(),entry("a",true,640,0));
        entries.insert("different-account".into(),entry("b",true,640,1));
        assert_eq!(choose(&f,&entries).unwrap().1.hash,"a");
        entries.insert("larger-copy.jpg".into(),entry("a",true,1024,0));
        assert_eq!(choose(&f,&entries).unwrap().1.side,1024);
        entries.insert("ambiguous".into(),entry("c",true,640,0));
        assert!(choose(&f,&entries).is_none());
        entries.remove(Path::new("ambiguous"));
        entries.insert("conflicting-copy".into(),entry("a",true,640,2));
        assert!(choose(&f,&entries).is_none());
        assert!(feature(32,32,&vec![255;32*32*4]).is_none());
    }
    fn bmp(side:usize,variant:u8)->Vec<u8>{
        let pixels=pic(side,variant,false);
        let mut b=vec![0u8;54];
        b[..2].copy_from_slice(b"BM");
        b[2..6].copy_from_slice(&((54+pixels.len()) as u32).to_le_bytes());
        b[10..14].copy_from_slice(&54u32.to_le_bytes());
        b[14..18].copy_from_slice(&40u32.to_le_bytes());
        b[18..22].copy_from_slice(&(side as i32).to_le_bytes());
        b[22..26].copy_from_slice(&(-(side as i32)).to_le_bytes());
        b[26..28].copy_from_slice(&1u16.to_le_bytes());
        b[28..30].copy_from_slice(&32u16.to_le_bytes());
        b[34..38].copy_from_slice(&(pixels.len() as u32).to_le_bytes());
        b.extend(pixels);b
    }
    #[test]fn qq_cache_offline_match_and_mapping(){
        let root=std::env::temp_dir().join(format!("fw-qq-offline-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        let d=root.join("account").join("nt_qq").join("nt_data").join("avatar").join("user").join("ab");
        fs::create_dir_all(&d).unwrap();
        let p=d.join("b_abcdef0123456789abcdef0123456789");
        let small=d.join("s_abcdef0123456789abcdef0123456789");
        fs::write(&p,bmp(640,0)).unwrap();fs::write(&small,bmp(96,0)).unwrap();
        let reference=pic(32,0,true);
        let copy=p.with_extension("jpg");fs::copy(&p,&copy).unwrap();
        assert_eq!(confirmed_source(&copy,(32,&reference)).unwrap().0,640);
        assert!(confirmed_source(&copy,(32,&pic(32,2,false))).is_none());
        fs::remove_file(copy).unwrap();
        let result=local_avatar(vec![root.clone()],Some("100001"),true,Some((32,&reference))).unwrap();
        assert_eq!((result.0,result.1),(640,640));
        assert!(local_avatar(vec![root.clone()],Some("100002"),false,None).is_none());
        assert!(local_avatar(vec![root.clone()],Some("100001"),false,None).is_some());
        let changed=pic(32,2,false);
        assert!(local_avatar(vec![root.clone()],Some("100001"),false,Some((32,&changed))).is_none());
        assert!(local_avatar(vec![root.clone()],Some("100001"),false,None).is_none());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]fn qq_cache_custom_root_and_invalidation(){
        let root=std::env::temp_dir().join(format!("fw-qq-cache-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        let d=root.join("account").join("nt_qq").join("nt_data").join("avatar").join("user").join("ab");
        fs::create_dir_all(&d).unwrap();
        let p=d.join("b_abcdef0123456789abcdef0123456789");
        fs::write(&p,[255,216,255,0]).unwrap();
        let dirs=user_dirs(&[root.clone()]);
        let files=discover_files(&dirs).unwrap();
        assert_eq!(files.len(),1);
        let (big,hash,st)=files.values().next().unwrap();
        assert!(*big);
        let path=p.canonicalize().unwrap();
        let mut es=BTreeMap::new();
        let mut e=entry(hash,true,640,0);e.stamp=st.clone();es.insert(path.clone(),e);
        let m=Mapping{path:path.clone(),stamp:st.clone(),hash:hash.clone()};
        assert!(safe_mapping(&m,&es));
        assert!(decode(&path).is_none()); // corrupted JPEG, even though header is valid
        fs::write(&p,b"not an image").unwrap();
        assert!(!safe_mapping(&m,&es));assert!(read_image(&path).is_none());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]fn wechat_native_cache_requires_unambiguous_reference(){
        let r=feature(32,32,&pic(32,0,true)).unwrap();
        let st=Stamp{len:1,sec:1,nano:0};
        let mut e=BTreeMap::new();
        let f=feature(640,640,&pic(640,0,false)).unwrap();
        e.insert("a".into(),(st.clone(),640,f.clone()));
        e.insert("b".into(),(st.clone(),320,f));
        e.insert("other".into(),(st.clone(),640,feature(640,640,&pic(640,2,false)).unwrap()));
        assert_eq!(wechat_choose(&r,&e).unwrap(),Path::new("a"));
        assert!(wechat_choose(&feature(32,32,&pic(32,1,false)).unwrap(),&e).is_none());
    }

}
