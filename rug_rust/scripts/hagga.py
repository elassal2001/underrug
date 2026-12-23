"""Rebuild the skinned character. Requires numpy and scipy.
Run from rug_rust with python scripts/hagga.py [portrait.png wardrobe.png].
Default rebuilds reuse both embedded images. Clothing UV landmarks are
in pixels on the 1774 x 887 costume sheet, scaled at export.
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
    portrait=action=="Portrait"
    pivot=action=="Pivot"
    breath=sin(phase)*.004 if idle or portrait else 0
    gait=cos(phase) if walk else 0
    # The eyes lead the hands. A smaller, later motion passes down the shawl.
    work=sweep or under
    load=smooth(t/.16)-smooth((t-.26)/.22) if work else 0
    lag=(sin(tau*(t-.09))+.54)*.65 if work else 0
    lean=(.14+.29*f-.046*load if sweep else .32+.37*f-.04*load if under else
          .14+.18*lift if action=="Lift" else .082*walk+.03*idle)
    sway=-.028*lift+.008*gait+.024*f-.013*load
    hip=v([sway-.052*lean,.51+breath-.012*gait*gait-.044*lean-.008*load,-.014*gait])
    torso=rot("z",-lean)*rot("y",.68+.115*gait+.19*f-.065*load)
    joint("Spine",hip,torso)
    head=hip+torso.apply([0,.398,.012])
    turn=.28+.15*sin(phase) if idle else .93+.10*gait
    pitch=.055+.025*sin(phase)
    if walk: pitch=.16+.034*cos(2*phase)
    if work or action=="Lift":
        turn=1.12+.12*f
        pitch=.58+.14*lift-.18*f+.047*load
    if portrait or pivot: turn=.68
    joint("Head",head,rot("z",-.18*lean)*rot("y",turn)*rot("x",pitch),(.82,.82,.82))
    for detail in ("Eyelids","Jaw","Brow"):
        bones[detail]=bones["Head"]
    joint("Veil",hip+torso.apply([0,.277,-.07]),rot("z",.09*gait-lean*.86+.06*lag+.016*sin(phase))*rot("y",.68+.09*f))
    for s in (-1,1):
        a=hip+v([.028*s,0.,-.053*s])
        stride=(t+(.5 if s<0 else 0))%1
        x=.16-.64*stride if stride<.5 else -.16+.32*smooth((stride-.5)*2)
        swing=max(0,-sin(stride*tau)) if walk else 0.
        step=.064*swing
        foot=v([.048*s+(x if walk else 0.),.034+step,-.053*s])
        if action in ("Lift","Under") and s==1:
            foot[0]=.196+.19*lift
            foot[1]+=.036*lift
        knee=bend(a,foot,v([1.,0.,-.2*s]),.239)
        limb("Thigh"+str(s),a,knee)
        limb("Calf"+str(s),knee,foot)
        joint("Boot"+str(s),foot,rot("z",-.30*swing*cos((stride-.5)*tau)+.10*lift*(s==1))*rot("y",(-.89 if pivot or portrait else -.13)))
    # Move fabric over the raised thigh, preserving the heel-side hem.
    for side in [-1,1]:
        reach=max(0.,lift if side==1 else 0.)
        swing=side*(.039*abs(gait)+.012*sin(phase)) if walk else .009*lag-.015*load
        # A wider, heavier lower skirt moves later than the knees.
        joint("Hem"+str(side),[swing+.143*reach,.51+.041*reach+.009*abs(gait),0.],
              rot("z",swing+.145*reach)*rot("y",.68),
              (1.+.13*abs(gait),1.-.085*reach,1.+.17*abs(gait)+.19*reach))
    if sweep or under:
        x=.012+.738*f if under else .13+.43*f
        y=.003+.063*sin(pi*max(0,(t-.66)/.34))
    else:
        x=.24+.025*gait-.18*lift
        y=.002+.063*walk+.012*abs(gait)+.012*lift
    tip=v([x,y,.165+.065*lift])
    if pivot:
        tip=rot("y",.68).apply([0,.033,.26])
    grip=hip+torso.apply([.035,.142,.155])
    grip[2]=.148
    grip[0]+=.062*f if under or sweep else (.07+.016*gait)
    if walk:
        grip[1]+=.021*sin(phase)
    grip[2]+=.035*lift
    if portrait or idle:
        tip[0]+=.076
        grip[0]+=.031
        grip[1]-=.026
    if pivot:
        grip=rot("y",.68).apply([0,.617,.216])
    if work:
        grip[1]+=.017*load-.041*f
    d=grip-tip
    d/=np.linalg.norm(d)
    joint("Broom",tip,aim(d))
    # The ends drag and spread while loaded, then spring free on the return.
    pressure=(.5+.5*sin(pi*f))*smooth((.76-t)/.1) if work else 0.
    br=aim(d)*rot("z",-.12*pressure)
    joint("Brush",tip+.124*d-br.apply([0,.124,0]),br)
    joint("StrawEnds",tip+v([-.016*pressure,0,0]),rot("y",.10*gait),
          (1.+.14*pressure,1.,1.+.15*pressure))
    for s in (-1,1):
        shoulder=hip+torso.apply([.099*s,.217,0])
        height=min(.717,np.linalg.norm(grip-tip)+(-.102 if s==-1 else .071))
        hand=tip+d*height
        hand[2]-=s*.003
        elbow=bend(shoulder,hand,v([-.52,-1.05,-s*.61]),.179)
        limb("Sleeve"+str(s),shoulder,elbow)
        limb("Forearm"+str(s),elbow,hand)
        joint("Hand"+str(s),hand,aim(d)*rot("y",.28*s+.08*f))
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
    # Inverse transpose for bones stretched along the limb axis.
    normal=normals.reshape(-1,3)/scale
    normal/=np.maximum(np.linalg.norm(normal,axis=1)[:,None],1e-8)
    N.extend(r.apply(normal))
    for i in range(rows):
        for j in range(cols):
            U.append(uv[i][j] if uv is not None else [0.,0.])
            weight=smooth((-grid[i,j,1]+.036)/.32) if hem else 0
            front=smooth((grid[i,j,0]*.78+grid[i,j,2]*.63+.115)/.23)
            J.append([names.index(bone),names.index("Hem1"),names.index("Hem-1"),0])
            W.append([1-weight,weight*front,weight*(1-front),0.])
            if bone=="Brush" and mat!="binding":
                w=1-smooth(grid[i,j,1]/.093)
                J[-1]=[names.index("Brush"),names.index("StrawEnds"),0,0]
                W[-1]=[1-w,w,0.,0.]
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
                # The brow and upper lid overlap at the crease. Split their
                # influence without extrapolating the head in the other direction.
                total=lids+jaw+brow
                factor=1./max(1.,total)
                W[-1]=[max(0.,1.-total),lids*factor,jaw*factor,brow*factor]
            if i and (closed or j+1<cols):
                a=base+(i-1)*cols+j
                b=base+(i-1)*cols+(j+1)%cols
                I.extend([a,b,a+cols,a+cols,b,b+cols])

def lathe(bone,mat,rings,at=(0.,0.,0.),fold=0,n=24,hem=False,arc=pi):
    grid=[];uv=[]
    tile=mat in ("umber","flax","linen","sand","blouse")
    for y,rx,rz in rings:
        row=[];uvrow=[]
        for j,t in enumerate(np.linspace(-arc,arc,n,endpoint=arc!=pi)):
            k=1.+fold*(sin(12*t+y*3)+.34*cos(19*t-y*4)+.2*sin(24*t+9*y))
            drape=0.
            if bone=="Spine" and mat=="linen":
                drape=-.032*cos(t)+.014*sin(2*t+.65)+.007*sin(3*t)
            if hem and y<0:
                drape+=.011*sin(3*t+.5)*(-y/.4)
            back=0.
            if bone=="Veil":
                # Tuck the upper end inside the cowl and let the tail fan
                # over the back, remaining attached during the bend.
                back=.052*smooth((y+.027)/.1)-.008*smooth((-y-.03)/.08)
                drape+=.012*sin(3*t+.2)*smooth((y+.178)/.08)
            row.append(v([rx*sin(t)*k,y+drape,rz*cos(t)*k+back])+at)
            if tile:
                h=(y-rings[0][0])/(rings[-1][0]-rings[0][0])
                u=sin(t)
                if mat=="umber":
                    # Avoid the apron, arms and broom on the turntable.
                    x=1107+56*sin(2*t)
                    yy=773-302*h
                elif mat=="flax":
                    x=198+(86-23*h)*sin(t)
                    yy=582-239*h
                elif mat=="sand":
                    x=197+65*u
                    yy=341-12*h
                elif mat=="linen":
                    x=203+52*u
                    yy=223-46*h-14*u*u
                    if bone=="Veil":
                        x=1107+(10+36*h)*u
                        yy=308-176*h
                elif bone=="Spine":
                    x=200+64*sin(2*t)
                    yy=325-83*h-16*u*u
                else:
                    x=108-27*h+14*u
                    yy=239+188*h
                    if bone.startswith("Forearm"):
                        x=77+16*u
                        yy=341+111*h
                uvrow.append([x/1774,yy/887])
        grid.append(row)
        uv.append(uvrow)
    surface(bone,mat,grid,uv if tile else None,closed=arc==pi,hem=hem)

def oval(bone,mat,at,size,n=16):
    x,y,z=size
    lathe(bone,mat,[(y*sin(t),x*cos(t),z*cos(t)) for t in np.linspace(-1.56,1.56,12)],at,n=n)

def band(bone,mat,y,h,x,z,**kwargs):
    lathe(bone,mat,[(y-h/2,x,z),(y+h/2,x,z)],**kwargs)

# Full skirt and linen apron, weighted from the waist to a swaying hem.
lathe("Spine","umber",[(-.435,.182,.161),(-.407,.178,.158),(-.379,.17,.154),
    (-.33,.166,.145),(-.287,.158,.137),(-.228,.151,.131),(-.18,.145,.127),
    (-.135,.142,.124),(-.096,.137,.121),(-.058,.133,.115),(-.023,.127,.111),
    (.01,.122,.105),(.035,.114,.10),(.055,.108,.095)],fold=.052,n=96,hem=True)
lathe("Spine","blouse",[(.031,.111,.096),(.064,.112,.098),(.074,.116,.102),(.096,.114,.101),
    (.138,.121,.115),(.164,.124,.12),(.183,.124,.116),(.205,.123,.107),
    (.222,.126,.094),(.239,.119,.085),(.254,.108,.074),(.28,.071,.064)],fold=.019,n=64)
lathe("Spine","flax",[(-.25,.16,.145),(-.22,.159,.142),(-.175,.154,.138),(-.12,.153,.135),
    (-.085,.147,.129),(-.05,.142,.126),(-.02,.137,.121),(.015,.125,.117),(.055,.118,.106)],
    fold=.041,n=64,hem=True,arc=1.25)
lathe("Spine","sand",[(.034,.122,.113),(.041,.12,.111),(.05,.118,.109),(.057,.118,.11),
      (.063,.117,.106)],fold=.009,n=52)
# Asymmetric folds at the shoulder and an overlapping scarf tail.
lathe("Veil","linen",[(-.178,.001,.002),(-.16,.022,.012),(-.135,.042,.015),
      (-.10,.065,.019),(-.05,.086,.024),(-.024,.094,.029),(.013,.078,.03),
      (.041,.063,.022),(.068,.001,.001)],at=(0,0,-.043),fold=.046,n=48)
lathe("Spine","linen",[(.206,.078,.119),(.222,.102,.135),(.249,.104,.119),
   (.272,.096,.115),(.30,.09,.101),(.325,.08,.087),(.346,.074,.081),(.359,.060,.068),(.365,.048,.052)],fold=.033,n=64)
# Continuous wrapped hood. The inner turnover sits ahead of the cheek seam.
# The lower panel is skinned to both the clavicle and the head so the
# scarf stays tucked into the cowl when she looks down.
hood=[];tex=[]
for k,(rx,ry,z) in enumerate([
    (.0001,.0001,-.107),(.047,.067,-.096),(.077,.094,-.071),
    (.094,.11,-.035),(.096,.112,-.008),(.094,.11,.013),
    (.092,.107,.03),(.089,.106,.043),(.086,.102,.052),
    (.083,.101,.056),(.08,.1,.062),(.076,.098,.066),
    (.074,.094,.067),(.071,.091,.066),(.069,.09,.060),
    (.067,.089,.054),(.066,.088,.046),(.064,.084,.03)]):
    row=[];coords=[]
    for a in np.linspace(0,tau,96,endpoint=False):
        x,y=cos(a),sin(a)
        bottom=max(0.,-y)
        tail=bottom**2*smooth((13-k)/5)*smooth(k/3)
        tuck=.002*sin(4*a+.33*k)*smooth((14-k)/4)*smooth(k/3)
        row.append([rx*x+tuck,.001+ry*y-.043*tail-.004*bottom+tuck,
                    z+(.023*bottom+.012*tail-.014*x*x+.002*sin(3*a))*smooth(k/4)])
        # Map the hood by arc length, avoiding a gathered UV pole at the occiput.
        span=min(1,k/4)
        coords.append([(1104+(37*span+6*sin(.9*k))*x)/1774,
                       (93-46*span*y+2*k+20*tail)/887])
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
        z=.027+.061*max(0,1-rr*rr)**.53+.013*g(0,-.11,.18,.17)+.008*g(0,.08,.125,.40)
        z+=.006*g(.42*np.sign(x),-.09,.25,.24)-.005*g(.38*np.sign(x),.22,.23,.12)
        z+=.012*g(0,-.47,.39,.21)+.024*g(0,-.78,.46,.22)
        row.append([.083*x,-.003+.096*y,z])
        coords.append([.5+.472*x,.5-.47*y])
    face.append(row);uv.append(coords)
surface("Head","face",face,uv)
for s in (-1,1):
    a=str(s)
    # Only the stocking below the hem is visible. Keep the hidden knee
    # and upper shin out of the draw mesh as the leg swings under the apron.
    lathe("Calf"+a,"boot",[(.46,.031,.031),(.65,.029,.028),(1,.025,.024)])
    # Leather slip-on with a rounded toe, low heel and separate sole.
    oval("Boot"+a,"sole",(.024,-.025,0),(.073,.009,.033))
    oval("Boot"+a,"boot",(.025,-.012,0),(.071,.021,.033))
    oval("Boot"+a,"leather",(.002,.002,0),(.041,.027,.031))
    oval("Boot"+a,"boot",(-.008,-.023,0),(.037,.012,.032))
    lathe("Sleeve"+a,"blouse",[(-.24,.0001,.0001),(-.21,.022,.021),(-.17,.033,.031),(-.094,.046,.045),(.06,.052,.049),
        (.24,.051,.049),(.45,.048,.045),(.58,.046,.043),(.64,.043,.041),(.7,.045,.044),
        (.76,.042,.041),(.94,.041,.041),(1.03,.039,.038),(1.14,.014,.014)],fold=.041,n=30)
    lathe("Forearm"+a,"blouse",[(-.13,.02,.02),(-.035,.038,.037),(.12,.043,.043),
        (.19,.04,.039),(.26,.042,.042),(.36,.039,.038),(.48,.037,.036),
        (.57,.036,.034),(.61,.037,.036),(.69,.032,.032),(.75,.033,.033),
        (.82,.029,.028),(.84,.026,.025),(.92,.025,.024)],fold=.039,n=30)
    band("Forearm"+a,"skin",.938,.104,.019,.019)
    band("Forearm"+a,"embroidery",.934,.018,.021,.021)
    oval("Hand"+a,"skin",(.006,-.002,-.004),(.019,.027,.016))
    for i in range(4):
        y=.016-i*.0103
        r=.0057-.00035*i
        # Knuckles, proximal phalanges and tips wrap around the wooden handle.
        oval("Hand"+a,"skin",(.009,y,.009),(.011,r,.008),12)
        oval("Hand"+a,"finger",(-.003,y-.0005*i,.013),(.013-.001*i,r,.0055),12)
        oval("Hand"+a,"skin",(-.013,y-.001*i,.006),(.0056,r,.009),12)
    oval("Hand"+a,"skin",(.015,.007,.014),(.007,.012,.006))
    oval("Hand"+a,"finger",(.009,.014,.016),(.009,.006,.006))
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
    boot="402723",sole="211718",leather="633624",skin="ac6c50",finger="bc8060",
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
    if np.min(W)<0 or not np.allclose(np.sum(W,axis=1),1.):
        raise ValueError(f"Invalid skin weights in {mat}")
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
for action,seconds in [("Idle",4.),("Walk",.56),("Sweep",.62),("Lift",.62),("Under",.86),("Portrait",4.),("Pivot",.32)]:
    times=np.linspace(0,1,51)
    frames=[pose(action,t) for t in times]
    if action=="Walk":
        # Must match STRIDE_HEIGHTS in the desktop motion controller.
        for foot,stance in [("Boot1",times<=.5),("Boot-1",times>=.5)]:
            world_x=v([f[foot][0][0] for f in frames])+.64*times
            if np.ptp(world_x[stance])>1e-5:
                raise ValueError(f"{foot} slides during its support phase")
    if action in ("Sweep","Under"):
        for t,frame in zip(times,frames):
            if .16<=t<=.66 and frame["StrawEnds"][0][1]>.005:
                raise ValueError(f"{action} bristles lifted during ground contact")
            for hand in ("Hand1","Hand-1"):
                if np.linalg.norm(frame[hand][0]-frame["Broom"][0])>.75:
                    raise ValueError(f"{hand} slipped off the handle")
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
