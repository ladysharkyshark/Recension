# phase.py: asks 42 times, and shows at which point of every two seconds MusicBrainz is too busy
import http.client,ssl,time,os,urllib.parse,sys
ID=["810272e0-aef1-3d85-b2d3-e512e87fc38c","46482030-ef12-319c-9c5a-5d04c39d574b","f5093c06-23e3-404f-aeaa-40f72885ee3a"]
ctx=ssl.create_default_context(cafile="/root/.ccr/ca-bundle.crt" if os.path.exists("/root/.ccr/ca-bundle.crt") else None)
def connect():
    p=os.environ.get("HTTPS_PROXY")
    if p:
        u=urllib.parse.urlparse(p); c=http.client.HTTPSConnection(u.hostname,u.port,context=ctx,timeout=30); h={}
        if u.username:
            import base64; h={"Proxy-Authorization":"Basic "+base64.b64encode(f"{urllib.parse.unquote(u.username)}:{urllib.parse.unquote(u.password or '')}".encode()).decode()}
        c.set_tunnel("musicbrainz.org",443,h); return c
    return http.client.HTTPSConnection("musicbrainz.org",context=ctx,timeout=30)
c=connect(); rows=[]; due=time.time()
for n in range(42):
    time.sleep(max(0,due-time.time())); t=time.time(); due=t+1.27
    c.request("GET",f"/ws/2/release-group/{ID[n%3]}?fmt=json",headers={"User-Agent":"Recension/0.0.0 ( https://github.com/ladysharkyshark/Recension )"}); r=c.getresponse(); r.read()
    e=time.time(); rows.append((round(((t+e)/2)%2,2),r.status,r.getheader("X-RateLimit-Remaining"),(float(r.getheader("X-RateLimit-Reset") or 0)-t).__round__(2) if r.status==200 else None,r.getheader("Retry-After")))
for x in sorted(rows): print(*x)
