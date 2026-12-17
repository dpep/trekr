module Publishing
  def publish(message) = message
end

module Bus
  extend Publishing

  def self.ping = publish(:ping)
end

class Widget
  def save = :saved

  def update = save
end
