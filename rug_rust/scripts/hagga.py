"""Rebuild the skinned character. Requires numpy and scipy.
Run from rug_rust with python scripts/hagga.py [portrait.png cloth.png].
Without a new portrait the embedded texture is preserved verbatim.
"""
import json
import struct
import sys
from math import sin, cos, pi, exp
from pathlib import Path
import numpy as np
from scipy.spatial.transform import Rotation

out = Path("assets/witch/hagga.glb")
if len(sys.argv)==3:
    photo,cloth = [Path(arg).read_bytes() for arg in sys.argv[1:]]
else:
    old = out.read_bytes()
    n = struct.unpack_from("<I", old, 12)[0]
    doc = json.loads(old[20:20+n])
    def texture(index):
        view = doc["bufferViews"][doc["images"][index]["bufferView"]]
        i = 28+n+view["byteOffset"]
        return old[i:i+view["byteLength"]]
    photo,cloth=texture(0),texture(1)

v = np.array
tau = 2*pi
up = v([0.,1.,0.])
identity = Rotation.identity()

def rot(axis,angle):
    return Rotation.from_euler(axis,angle)

def aim(d):
    d=d/np.linalg.norm(d)
    axis=np.cross(up,d)
    return Rotation.from_rotvec(axis*(np.arccos(d[1].clip(-1,1))/max(np.linalg.norm(axis),1e-8)))

def smooth(t):
    t=max(0,min(t,1))
    return t*t*(3-2*t)

# Coordinates in body heights. Both hands solve toward points on one rigid shaft.
def pose(action,t):
    bones={}
    def joint(name,pos,r=identity,scale=(1,1,1)):
        bones[name]=(v(pos),r,v(scale))
    def limb(name,a,b):
        d=b-a
        joint(name,a,aim(d),(1,np.linalg.norm(d),1))
    def bend(a,b,pole,length):
        d=b-a
        w=np.linalg.norm(d)
        d/=w
        n=pole-d*np.dot(pole,d)
        return (a+b)*.5+n/np.linalg.norm(n)*max(.0001,length**2-.25*w*w)**.5
    idle=action=="Idle"
    walk=action=="Walk"
    under=action=="Under"
    sweep=action=="Sweep"
    lift=t if action=="Lift" else float(under)
    f=smooth((t-.16)/.50)-smooth((t-.66)/.34)
    phase=t*tau
    breath=sin(phase)*.005 if idle else 0
    gait=cos(phase) if walk else 0
    lean=(.12+.28*f if sweep else .34+.36*f if under else .34*lift+.07*walk)
    sway=(-.024*lift + .008*gait)
    hip=v([sway-.047*lean,.511+breath-.014*gait*gait-.052*lean,-.01*gait])
    torso=rot("z",-lean)*rot("y",.68+.095*gait)
    joint("Spine",hip,torso)
    head=hip+torso.apply([0,.387,.013])
    turn=.22+.20*sin(phase) if idle else .55+.11*gait
    if action=="Portrait": turn=.68
    joint("Head",head,rot("z",-.24*lean)*rot("y",turn)*rot("x",.48*lean+.07*walk+.035*sin(phase)),(.865,.865,.865))
    for detail in ("Eyelids","Jaw","Brow"):
        bones[detail]=bones["Head"]
    joint("Veil",hip+torso.apply([0,.277,-.07]),rot("z",.14*gait-lean*.45)*rot("y",.7))
    for s in (-1,1):
        a=hip+v([.028*s,0.,-.053*s])
        stride=(t+(.5 if s<0 else 0))%1
        x=.18-.72*stride if stride<.5 else -.18+.36*smooth((stride-.5)*2)
        step=.063*max(0,-sin(stride*tau)) if walk else 0.
        foot=v([.048*s+(x if walk else 0.),.032+step,-.053*s])
        if action in ("Lift","Under") and s==1:
            foot[0]=.19+.19*lift
            foot[1]+=.036*lift
        knee=bend(a,foot,v([1.,0.,-.2*s]),.239)
        limb("Thigh"+str(s),a,knee)
        limb("Calf"+str(s),knee,foot)
        joint("Boot"+str(s),foot,rot("z",step*2.1+.12*lift*(s==1)))
    # Move fabric over the raised thigh, preserving the heel-side hem.
    for side in [-1,1]:
        reach=max(0.,lift if side==1 else 0.)
        swing=side*(.026*gait+.015*sin(phase)) if walk else 0.
        joint("Hem"+str(side),[swing+.162*reach,.511+.022*reach,0.],
              rot("z",swing+.19*reach)*rot("y",.68),
              (1.+.13*abs(gait),1.-.12*reach,1.+.17*abs(gait)+.19*reach))
    if sweep or under:
        x=.012+.738*f if under else .13+.43*f
        y=.04+.063*sin(pi*max(0,(t-.66)/.34))
    else:
        x=.208+.025*gait-.15*lift
        y=.04+.038*walk+.013*abs(gait)
    tip=v([x,y,.165+.065*lift])
    grip=hip+torso.apply([.035,.142,.155])
    grip[2]=.148
    grip[0]+=.062*f if under or sweep else (.07+.016*gait)
    if walk:
        grip[1]+=.021*sin(phase)
    grip[2]+=.035*lift
    d=grip-tip
    d/=np.linalg.norm(d)
    joint("Broom",tip,aim(d))
    br=aim(d)*rot("z",(-.22*f if sweep or under else 0.))
    joint("Brush",tip+.124*d-br.apply([0,.124,0]),br)
    for s in (-1,1):
        shoulder=hip+torso.apply([.109*s,.238,0])
        height=np.linalg.norm(grip-tip)+(-.098 if s==-1 else .065)
        hand=tip+d*height
        hand[2]-=s*.01
        elbow=bend(shoulder,hand,v([-.65,-.89,-s*.63]),.176)
        limb("Sleeve"+str(s),shoulder,elbow)
        limb("Forearm"+str(s),elbow,hand)
        joint("Hand"+str(s),hand,aim(d))
    return bones

rest=pose("Idle",0)
names=list(rest)
groups={}
# Ring surfaces, with normals derived from their actual folds.
def surface(bone,mat,grid,uv=None,closed=True,hem=False):
    P,I,N,U,J,W=groups.setdefault(mat,([],[],[],[],[],[]))
    base=len(P)
    origin,r,scale=rest[bone]
    grid=v(grid)
    rows,cols,_=grid.shape
    du=np.roll(grid,-1,axis=1)-np.roll(grid,1,axis=1) if closed else np.gradient(grid,axis=1)
    dv=np.gradient(grid,axis=0)
    normals=np.cross(du,dv)
    normals/=np.maximum(np.linalg.norm(normals,axis=2)[:,:,None],1e-8)
    P.extend(origin+r.apply(grid.reshape(-1,3)*scale))
    N.extend(r.apply(normals.reshape(-1,3)))
    for i in range(rows):
        for j in range(cols):
            U.append(uv[i][j] if uv is not None else [0.,0.])
            weight=smooth((-grid[i,j,1]+.036)/.32) if hem else 0
            front=smooth((grid[i,j,0]*.78+grid[i,j,2]*.63+.115)/.23)
            J.append([names.index(bone),names.index("Hem1"),names.index("Hem-1"),0])
            W.append([1-weight,weight*front,weight*(1-front),0.])
            if mat=="linen" and bone=="Head":
                w=smooth((-grid[i,j,1]-.087)/.073)*smooth((13-i)/4)
                J[-1]=[names.index("Head"),names.index("Spine"),0,0]
                W[-1]=[1-w,w,0.,0.]
            if mat=="face":
                u,vv=uv[i][j]
                def weight_at(x,y,w,h):
                    return exp(-((abs(u-.5)-x)/w)**4-((vv-y)/h)**4)
                lids=weight_at(.19,.337,.093,.042)
                jaw=weight_at(0,.844,.223,.087)
                brow=weight_at(.19,.261,.119,.051)
                J[-1]=[names.index(n) for n in ("Head","Eyelids","Jaw","Brow")]
                W[-1]=[1-lids-jaw-brow,lids,jaw,brow]
            if i and (closed or j+1<cols):
                a=base+(i-1)*cols+j
                b=base+(i-1)*cols+(j+1)%cols
                I.extend([a,b,a+cols,a+cols,b,b+cols])

def lathe(bone,mat,rings,at=(0.,0.,0.),fold=0,n=24,hem=False,arc=pi):
    grid=[];uv=[]
    tile={"umber":(0,0),"flax":(0,1),"linen":(1,0),"sand":(1,0),"blouse":(1,1)}.get(mat)
    for y,rx,rz in rings:
        row=[];uvrow=[]
        for j,t in enumerate(np.linspace(-arc,arc,n,endpoint=arc!=pi)):
            k=1.+fold*(sin(12*t+y*3)+.34*cos(19*t-y*4)+.2*sin(24*t+9*y))
            drape=0.
            if bone=="Spine" and mat=="linen":
                drape=-.032*cos(t)+.014*sin(2*t+.65)+.007*sin(3*t)
            if hem and y<0:
                drape+=.011*sin(3*t+.5)*(-y/.4)
            row.append(v([rx*sin(t)*k,y+drape,rz*cos(t)*k])+at)
            if tile:
                u=j/(n-1)
                if arc==pi:
                    u=.5+.48*sin(t*.96)
                start,end=rings[0][0],rings[-1][0]
                vv=1.-(y-start)/(end-start)
                if mat=="blouse" and bone!="Spine":vv=1.-vv
                uvrow.append([.5*tile[0]+.008+.484*u,.5*tile[1]+.008+.484*vv])
        grid.append(row)
        uv.append(uvrow)
    surface(bone,mat,grid,uv if tile else None,closed=arc==pi,hem=hem)

def oval(bone,mat,at,size,n=16):
    x,y,z=size
    lathe(bone,mat,[(y*sin(t),x*cos(t),z*cos(t)) for t in np.linspace(-1.56,1.56,12)],at,n=n)

def band(bone,mat,y,h,x,z,**kwargs):
    lathe(bone,mat,[(y-h/2,x,z),(y+h/2,x,z)],**kwargs)

# Full skirt and linen apron, weighted from the waist to a swaying hem.
lathe("Spine","umber",[(-.429,.174,.155),(-.407,.172,.152),(-.379,.169,.15),
    (-.33,.166,.145),(-.287,.158,.137),(-.228,.151,.131),(-.18,.145,.127),
    (-.135,.142,.124),(-.096,.137,.121),(-.058,.133,.115),(-.023,.127,.111),
    (.01,.122,.105),(.035,.114,.10),(.055,.108,.095)],fold=.041,n=96,hem=True)
lathe("Spine","blouse",[(.031,.111,.096),(.064,.112,.098),(.074,.116,.102),(.096,.114,.101),
    (.138,.121,.115),(.164,.124,.12),(.183,.124,.116),(.205,.123,.107),
    (.228,.126,.094),(.243,.119,.081),(.257,.096,.067),(.28,.061,.061)],fold=.019,n=64)
lathe("Spine","flax",[(-.25,.16,.145),(-.22,.159,.142),(-.175,.154,.138),(-.12,.153,.135),
    (-.085,.147,.129),(-.05,.142,.126),(-.02,.137,.121),(.015,.125,.117),(.055,.118,.106)],
    fold=.041,n=64,hem=True,arc=1.25)
lathe("Spine","sand",[(.034,.122,.113),(.041,.12,.111),(.05,.118,.109),(.057,.118,.11),
      (.063,.117,.106)],fold=.009,n=52)
# Asymmetric folds at the shoulder and an overlapping scarf tail.
oval("Veil","linen",(0,-.061,-.036),(.071,.147,.037))
lathe("Spine","linen",[(.193,.071,.112),(.222,.102,.127),(.249,.121,.124),
   (.272,.108,.117),(.3,.088,.106),(.325,.079,.085),(.359,.071,.073)],fold=.033,n=64)
# Continuous wrapped hood. The inner turnover sits ahead of the cheek seam.
# The lower panel is skinned to both the clavicle and the head so the
# scarf stays tucked into the cowl when she looks down.
hood=[];tex=[]
for k,(rx,ry,z) in enumerate([
    (.002,.004,-.117),(.047,.07,-.105),(.079,.098,-.073),
    (.094,.11,-.035),(.096,.112,-.008),(.094,.11,.013),
    (.092,.107,.03),(.089,.106,.043),(.086,.102,.052),
    (.083,.101,.056),(.08,.1,.062),(.076,.098,.066),
    (.074,.094,.067),(.071,.091,.065),(.069,.09,.060),
    (.067,.089,.054),(.066,.088,.046),(.064,.084,.03)]):
    row=[];coords=[]
    for a in np.linspace(0,tau,96,endpoint=False):
        x,y=cos(a),sin(a)
        bottom=max(0.,-y)
        tail=bottom**2*smooth((13-k)/5)
        tuck=.003*sin(4*a+.33*k)*smooth((14-k)/4)
        row.append([rx*x+tuck,.001+ry*y-.043*tail-.004*bottom+tuck,
                    z+.015*bottom+.009*tail-.009*x*x+.002*sin(3*a)])
        coords.append([.748+(.082+.008*k)*x,.252-(.084+.008*k)*y])
    hood.append(row);tex.append(coords)
surface("Head","linen",hood,tex)

# Frontal skin relief. Nose bridge, tip, cheeks and eye sockets are modeled
# on the portrait, while the back of the head stays under the headscarf.
face=[];uv=[]
for rr in np.linspace(1,.001,54):
    row=[];coords=[]
    for a in np.linspace(0,tau,96,endpoint=False):
        x=rr*cos(a); y=rr*sin(a)
        def g(cx,cy,w,h):
            return exp(-((x-cx)/w)**2-((y-cy)/h)**2)
        z=.035+.054*max(0,1-rr*rr)**.72+.012*g(0,-.11,.18,.17)+.009*g(0,.08,.125,.40)
        z+=.006*g(abs(x),-.07,.22,.20)-.006*g(abs(x),.22,.19,.12)+.011*g(0,-.50,.35,.2)+.019*g(0,-.785,.37,.17)
        row.append([.084*x,-.005+.093*y,z])
        coords.append([.5+.499*x,.5-.499*y])
    face.append(row);uv.append(coords)
surface("Head","face",face,uv)
for s in (-1,1):
    a=str(s)
    for part in ("Thigh","Calf"):
        lathe(part+a,"boot",[(0,.042,.041),(1,.032,.031)])
    # Leather slip-on with a rounded toe, low heel and separate sole.
    oval("Boot"+a,"sole",(.028,-.025,0),(.076,.009,.034))
    oval("Boot"+a,"boot",(.03,-.012,0),(.075,.022,.034))
    oval("Boot"+a,"leather",(.008,.004,0),(.047,.032,.033))
    oval("Boot"+a,"boot",(-.008,-.023,0),(.037,.012,.032))
    lathe("Sleeve"+a,"blouse",[(-.19,.012,.012),(-.13,.034,.032),(-.03,.049,.046),(.12,.052,.049),
        (.24,.051,.049),(.45,.048,.045),(.58,.046,.043),(.64,.043,.041),(.7,.045,.044),
        (.76,.042,.041),(.94,.041,.041),(1.03,.039,.038),(1.14,.014,.014)],fold=.041,n=30)
    lathe("Forearm"+a,"blouse",[(-.13,.02,.02),(-.035,.038,.037),(.12,.043,.043),
        (.19,.04,.039),(.26,.042,.042),(.36,.039,.038),(.48,.037,.036),
        (.57,.036,.034),(.61,.037,.036),(.69,.032,.032),(.75,.033,.033),
        (.82,.029,.028),(.84,.026,.025),(.92,.025,.024)],fold=.039,n=30)
    band("Forearm"+a,"skin",.938,.104,.019,.019)
    band("Forearm"+a,"embroidery",.934,.018,.021,.021)
    oval("Hand"+a,"skin",(.005,0,0),(.021,.032,.019))
    for i in range(4):
        oval("Hand"+a,"finger",(-.006,.019-i*.012,.014),(.018,.0065,.0085),10)
        oval("Hand"+a,"skin",(-.017,.019-i*.012,.006),(.008,.0063,.011),10)
    oval("Hand"+a,"skin",(.014,.012,.015),(.009,.018,.009))
band("Broom","wood",.42,.661,.007,.007)
oval("Broom","wood",(0,.748,0),(.007,.009,.007))
lathe("Brush","straw",[(0,.065,.032),(.065,.047,.028),(.121,.017,.015),(.14,.009,.009)],fold=.073,n=56)
for i in range(34):
    t=tau*i/34
    surface("Brush","honey" if i%2 else "wood",
        [[[x*cos(t)+.0018*sin(b),y,z*sin(t)+.0018*cos(b)] for b in np.linspace(0,tau,5,endpoint=False)]
        for x,y,z in [(.067,-.004*sin(i),.034),(.049,.066,.029),(.018,.116,.015)]])
for y,x,z in [(.072,.047,.029),(.094,.034,.024),(.12,.023,.019)]:
    band("Brush","binding",y,.008,x,z)

palette=dict(blouse="ffffff",umber="8a4a31",embroidery="dfaf6e",flax="b69775",sand="cab197",linen="e2cab0",
    boot="402723",sole="211718",leather="633624",skin="bd7953",finger="db986f",
    wood="976036",straw="bb823a",honey="edb95e",binding="733031",face="ffffff")
binary=bytearray()
views=[];access=[];anims=[];prims=[];mats=[]
def block(data):
    views.append(dict(buffer=0,byteOffset=len(binary),byteLength=len(data)))
    binary.extend(data)
    binary.extend(bytes((-len(binary))%4))
    return len(views)-1
def acc(data,kind,component=5126,bounds=False):
    arr=np.asarray(data,dtype={5126:"<f4",5125:"<u4",5123:"<u2"}[component])
    obj=dict(bufferView=block(arr.tobytes()),componentType=component,count=len(arr),type=kind)
    if bounds:
        obj.update(min=arr.min(axis=0).reshape(-1).tolist(),max=arr.max(axis=0).reshape(-1).tolist())
    access.append(obj)
    return len(access)-1
for mat,(P,I,N,U,J,W) in groups.items():
    material=dict(baseColorFactor=[x/255 for x in bytes.fromhex(palette[mat])]+[1.],metallicFactor=0.,roughnessFactor=.86)
    if mat in ("face","linen","sand","umber","flax","blouse"):
        material.update(baseColorTexture=dict(index=0 if mat=="face" else 1),baseColorFactor=[1.,1.,1.,1.])
    mats.append(dict(name=mat,pbrMetallicRoughness=material,doubleSided=True))
    attrs=dict(POSITION=acc(P,"VEC3",bounds=True),NORMAL=acc(N,"VEC3"),TEXCOORD_0=acc(U,"VEC2"),
               JOINTS_0=acc(J,"VEC4",5123),WEIGHTS_0=acc(W,"VEC4"))
    prims.append(dict(attributes=attrs,indices=acc(I,"SCALAR",5125),material=len(mats)-1))
nodes=[];binds=[]
for name,(p,r,scale) in rest.items():
    nodes.append(dict(name=name,translation=p.tolist(),rotation=r.as_quat().tolist(),scale=scale.tolist()))
    m=np.eye(4);m[:3,:3]=r.as_matrix()@np.diag(scale);m[:3,3]=p
    binds.append(np.linalg.inv(m).T.reshape(-1))
root=len(nodes)
nodes.extend([dict(name="HaggaRig",children=list(range(root))),dict(name="Hagga",mesh=0,skin=0)])
for action,seconds in [("Idle",4.),("Walk",.56),("Sweep",.62),("Lift",.62),("Under",.86),("Portrait",4.)]:
    times=np.linspace(0,1,51)
    frames=[pose(action,t) for t in times]
    clock=acc(times*seconds,"SCALAR",bounds=True)
    channels=[];samplers=[]
    for j,name in enumerate(names):
        for k,path in enumerate(("translation","rotation","scale")):
            values=[f[name][k] for f in frames]
            if k==1:values=[r.as_quat() for r in values]
            channels.append(dict(sampler=len(samplers),target=dict(node=j,path=path)))
            samplers.append(dict(input=clock,output=acc(values,"VEC4" if k==1 else "VEC3")))
    anims.append(dict(name=action,channels=channels,samplers=samplers))
doc=dict(asset=dict(version="2.0",generator="Under The Rug / Hagga"),scene=0,scenes=[dict(nodes=[root,root+1])],
    nodes=nodes,skins=[dict(joints=list(range(root)),skeleton=root,inverseBindMatrices=acc(binds,"MAT4"))],
    meshes=[dict(primitives=prims)],materials=mats,images=[dict(bufferView=block(data),mimeType="image/png") for data in (photo,cloth)],
    textures=[dict(source=0),dict(source=1)],bufferViews=views,accessors=access,animations=anims,buffers=[dict(byteLength=len(binary))])
data=json.dumps(doc,separators=(",",":")).encode()
data+=b" "*((-len(data))%4)
out.write_bytes(struct.pack("<4sIII4s",b"glTF",2,28+len(data)+len(binary),len(data),b"JSON")+data+
                struct.pack("<I4s",len(binary),b"BIN\x00")+binary)
