<?xml version="1.0" encoding="UTF-8"?>
<tileset version="1.10" tiledversion="1.12.2" name="set" tilewidth="4" tileheight="4" tilecount="4" columns="4">
 <image source="tiles.png" width="16" height="4"/>
 <tile id="1">
  <properties>
   <property name="solid" type="bool" value="true"/>
  </properties>
 </tile>
 <tile id="2">
  <properties>
   <property name="emissive" type="float" value="0.5"/>
  </properties>
 </tile>
 <tile id="3">
  <animation>
   <frame tileid="3" duration="100"/>
   <frame tileid="0" duration="100"/>
  </animation>
 </tile>
</tileset>
