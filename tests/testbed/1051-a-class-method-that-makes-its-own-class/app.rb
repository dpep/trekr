class Base
  def self.current = @current ||= new

  def self.go = current.run

  def run = 1
end

class Sub < Base
  def self.current = @current ||= new
end

class Widget
  def spin = 1
end

class Factory
  def fabricate = Widget.new
end

class Gadget
  def self.fabricate = new
end

def use(maker) = maker.fabricate.spin
