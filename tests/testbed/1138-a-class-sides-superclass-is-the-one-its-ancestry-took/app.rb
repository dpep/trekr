class Parent
  class Pool
    def self.cx; end
    def ix; end
  end
end

class Child < Parent
  class Pool < Pool
  end
end

Child::Pool.cx
Child::Pool.new.ix

class Widget
  def self.wx; end
  def wi; end
end

module Admin
  class Widget < Widget
  end
end

Admin::Widget.wx
Admin::Widget.new.wi

class Tank
  def self.tx; end
end

class Holder < Parent
  class Tank < ::Tank
  end
end

Holder::Tank.tx

class Orphan < Missing
end

Orphan.zx

module Mod
  def self.mx; end
end

class Bad < Mod
end

Bad.mx
