require "singleton"

class Hidden
  private_class_method :new

  def self.build
    new
  end

  def copy
    self.class.new
  end
end

class Sub < Hidden
end

class Opened < Hidden
  public_class_method :new
end

class Config
  include Singleton
end

Hidden.new
Sub.new
Opened.new
Hidden.build
Config.new
Config.allocate
Config.instance
