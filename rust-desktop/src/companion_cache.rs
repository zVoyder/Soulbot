//! Single idle companion slot; no capture leases, archives or user audio in this state machine.
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
#[derive(Clone,Debug,Eq,PartialEq)]
pub(crate) struct WarmKey{
    pub epoch:u64,
    pub language:Option<&'static str>,
    pub packages:Vec<String>,
}
#[derive(Clone)]
pub(crate) struct WarmTicket{
    pub key:WarmKey,
    pub nonce:String,
    pub cancel:Arc<AtomicBool>,
}
impl WarmTicket{
    fn same(&self,other:&Self)->bool{Arc::ptr_eq(&self.cancel,&other.cancel)}
    fn stop(&self){self.cancel.store(true,Ordering::Release);}
}
pub(crate) struct CompanionCache<T>{
    pending:Option<WarmTicket>,
    ready:Option<(WarmTicket,T)>,
}
impl<T> Default for CompanionCache<T>{fn default()->Self{Self{pending:None,ready:None}}}
impl<T> CompanionCache<T>{
    /// Caller serializes heavy setup separately. Superseded jobs receive a cancellation flag,
    /// and stale completions cannot publish or resurrect their engine.
    pub fn begin(&mut self,key:WarmKey,nonce:String)->WarmTicket{
        self.cancel(None);
        let ticket=WarmTicket{key,nonce,cancel:Arc::new(AtomicBool::new(false))};
        self.pending=Some(ticket.clone());ticket
    }
    pub fn ready_for(&self,key:&WarmKey)->Option<&T>{
        self.ready.as_ref().filter(|(t,_)|&t.key==key&&!t.cancel.load(Ordering::Acquire)).map(|(_,value)|value)
    }
    pub fn rename_ready(&mut self,key:&WarmKey,nonce:String){
        if let Some((ticket,_))=self.ready.as_mut().filter(|(t,_)|&t.key==key){ticket.nonce=nonce;}
    }
    pub fn complete(&mut self,ticket:&WarmTicket,value:T)->bool{
        if ticket.cancel.load(Ordering::Acquire)||!self.pending.as_ref().is_some_and(|p|p.same(ticket)){return false;}
        self.pending.take();
        self.ready=Some((ticket.clone(),value));true
    }
    pub fn fail(&mut self,ticket:&WarmTicket){
        if self.pending.as_ref().is_some_and(|p|p.same(ticket)){self.pending.take();}
    }
    pub fn cancel(&mut self,nonce:Option<&str>){
        if self.pending.as_ref().is_some_and(|p|nonce.is_none_or(|n|n==p.nonce)){
            if let Some(ticket)=self.pending.take(){ticket.stop();}
        }
        if self.ready.as_ref().is_some_and(|(p,_)|nonce.is_none_or(|n|n==p.nonce)){
            if let Some((ticket,_))=self.ready.take(){ticket.stop();}
        }
    }
    /// One actual capture takes ownership. Its fresh lease/coordinator/tickets
    /// are initialized separately; the selected verified engine is not reloaded.
    pub fn take(&mut self,key:&WarmKey)->Option<T>{
        if let Some(ticket)=self.pending.take(){ticket.stop();}
        match self.ready.take(){
            Some((ticket,value)) if &ticket.key==key&&!ticket.cancel.load(Ordering::Acquire)=>Some(value),
            Some((ticket,_))=>{ticket.stop();None},
            None=>None,
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn key(epoch:u64,lang:&'static str,pkg:&str)->WarmKey{WarmKey{epoch,language:Some(lang),packages:vec![pkg.into()]}}
    #[test]fn reuse_once_and_reject_stale_completion(){
        let mut c=CompanionCache::default();let a=c.begin(key(1,"it","fast"),"a".into());
        let b=c.begin(key(2,"it","fast"),"b".into());assert!(a.cancel.load(Ordering::Acquire));
        assert!(!c.complete(&a,10));assert!(c.complete(&b,20));
        assert_eq!(c.ready_for(&b.key),Some(&20));assert_eq!(c.take(&b.key),Some(20));assert!(c.take(&b.key).is_none());
        assert!(!b.cancel.load(Ordering::Acquire));
    }
    #[test]fn model_language_and_character_mismatch_invalidate(){
        for changed in [key(2,"it","fast"),key(1,"en","fast"),key(1,"it","other")]{
            let mut c=CompanionCache::default();let a=c.begin(key(1,"it","fast"),"a".into());assert!(c.complete(&a,1));
            assert!(c.take(&changed).is_none());assert!(a.cancel.load(Ordering::Acquire));
        }
    }
    #[test]fn old_cancel_does_not_cancel_new_ready(){
        let mut c=CompanionCache::default();let a=c.begin(key(1,"it","fast"),"a".into());assert!(c.complete(&a,1));
        c.rename_ready(&a.key,"new".into());c.cancel(Some("a"));assert_eq!(c.ready_for(&a.key),Some(&1));
        c.cancel(Some("new"));assert!(a.cancel.load(Ordering::Acquire));assert!(c.ready_for(&a.key).is_none());
    }
    #[test]fn cancel_pending_and_failure_do_not_publish(){
        let mut c=CompanionCache::default();let a=c.begin(key(1,"it","fast"),"a".into());c.cancel(None);
        assert!(a.cancel.load(Ordering::Acquire));assert!(!c.complete(&a,1));
        let b=c.begin(key(1,"it","fast"),"b".into());c.fail(&b);assert!(!c.complete(&b,2));
    }
}
